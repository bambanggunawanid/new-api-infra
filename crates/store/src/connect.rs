use std::fs::OpenOptions;
use std::path::Path;
use std::time::{Duration, Instant};

use rusqlite::config::DbConfig;
use rusqlite::{Connection, OpenFlags};

use crate::StoreError;

/// What a connection is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    /// The one that changes things.
    Writer,
    Reader,
    /// Copies the whole database into a new file.
    Backup,
}

/// How long a connection waits for a lock before it answers [`StoreError::Busy`].
pub(crate) const BUSY: Duration = Duration::from_secs(5);

/// Opens the file without changing anything in it.
pub(crate) fn connect(path: &Path, role: Role) -> Result<Connection, StoreError> {
    let access =
        if role == Role::Writer { OpenFlags::SQLITE_OPEN_READ_WRITE } else { OpenFlags::SQLITE_OPEN_READ_ONLY };
    // One thread at a time uses a connection, so SQLite needs no lock of its own. No URI: a path is only a path.
    let c = Connection::open_with_flags(path, access | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    c.busy_timeout(BUSY)?;
    Ok(c)
}

/// Creates the file, readable for its owner only. SQLite gives its two side files the same permissions.
pub(crate) fn create(path: &Path) -> Result<(), StoreError> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?;
    Ok(())
}

/// The settings every connection needs (00-overview.md 4, rule 6). SQLite forgets most of them when it closes.
pub(crate) fn prepare(c: &Connection, role: Role) -> Result<(), StoreError> {
    if role == Role::Writer {
        let mode = write_ahead(c)?;
        if mode != "wal" {
            return Err(StoreError::Io(format!(
                "the file system does not support this database (journal mode {mode})"
            )));
        }
        c.pragma_update(None, "wal_autocheckpoint", 2_000)?;
        // Whatever is deleted is overwritten, so erased customers are gone from the file too.
        c.pragma_update(None, "secure_delete", true)?;
    }
    c.pragma_update(None, "journal_size_limit", 64 << 20)?;
    c.pragma_update(None, "synchronous", "FULL")?;
    c.pragma_update(None, "foreign_keys", true)?;
    // Without this, INSERT OR REPLACE would get around the triggers that keep the ledger append-only.
    c.pragma_update(None, "recursive_triggers", true)?;
    c.pragma_update(None, "trusted_schema", false)?;
    // The container has a read-only file system: nothing temporary may need a file.
    c.pragma_update(None, "temp_store", "MEMORY")?;
    c.pragma_update(None, "cache_size", if role == Role::Writer { -16_000 } else { -2_000 })?;
    c.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
    // A plan never depends on the values. Otherwise a table with an index for only some of its rows makes SQLite plan a kept
    // statement anew at every use: a quarter of all the work of a model request.
    c.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_QPSG, true)?;
    if role == Role::Reader {
        c.pragma_update(None, "query_only", true)?;
    }
    c.set_prepared_statement_cache_capacity(if role == Role::Writer { 256 } else { 128 });
    Ok(())
}

/// Switches a new file to write-ahead logging. When several servers do that at the same moment, SQLite answers "busy" at
/// once instead of waiting, because the two could wait for each other; so the waiting is done here.
fn write_ahead(c: &Connection) -> Result<String, StoreError> {
    let start = Instant::now();
    loop {
        match c.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get(0)).map_err(StoreError::from) {
            Err(StoreError::Busy) if start.elapsed() < BUSY => std::thread::sleep(Duration::from_millis(5)),
            mode => return mode,
        }
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::types::Value;

    use super::*;

    fn pragma(c: &Connection, name: &str) -> Value {
        c.pragma_query_value(None, name, |r| r.get(0)).unwrap()
    }

    #[test]
    fn rule_6_every_connection_has_the_settings_of_the_contract() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        create(&path).unwrap();
        let writer = connect(&path, Role::Writer).unwrap();
        prepare(&writer, Role::Writer).unwrap();
        writer.execute_batch("CREATE TABLE t (a)").unwrap();
        let reader = connect(&path, Role::Reader).unwrap();
        prepare(&reader, Role::Reader).unwrap();
        for c in [&writer, &reader] {
            for (name, value) in [
                ("journal_mode", Value::Text("wal".to_owned())),
                ("synchronous", Value::Integer(2)),
                ("foreign_keys", Value::Integer(1)),
                ("recursive_triggers", Value::Integer(1)),
                ("busy_timeout", Value::Integer(5_000)),
                ("trusted_schema", Value::Integer(0)),
                ("journal_size_limit", Value::Integer(64 << 20)),
                ("temp_store", Value::Integer(2)),
            ] {
                assert_eq!(pragma(c, name), value, "{name}");
            }
        }
        assert_eq!(pragma(&writer, "secure_delete"), Value::Integer(1));
        assert_eq!(pragma(&writer, "wal_autocheckpoint"), Value::Integer(2_000));
        assert_eq!(
            (pragma(&writer, "cache_size"), pragma(&reader, "cache_size")),
            (Value::Integer(-16_000), Value::Integer(-2_000))
        );
        assert!(reader.execute("INSERT INTO t VALUES (1)", ()).is_err());
        // Even a closure that switches the soft protection off cannot write.
        reader.pragma_update(None, "query_only", false).unwrap();
        assert!(reader.execute("INSERT INTO t VALUES (1)", ()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn the_file_and_its_side_files_belong_to_their_owner_only() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        create(&path).unwrap();
        let c = connect(&path, Role::Writer).unwrap();
        prepare(&c, Role::Writer).unwrap();
        c.execute_batch("CREATE TABLE t (a)").unwrap();
        for name in ["t.db", "t.db-wal", "t.db-shm"] {
            let mode = std::fs::metadata(dir.path().join(name)).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{name}: {mode:o}");
        }
    }

    /// Versions before 3.51.3 can lose committed data when two programs share a file.
    #[test]
    fn rule_6_the_sqlite_inside_is_new_enough() {
        assert!(rusqlite::version_number() >= 3_051_003, "{}", rusqlite::version());
    }

    /// Two copies of SQLite in one program would break each other's file locks.
    #[test]
    fn rule_6_only_one_copy_of_sqlite_is_in_the_program() {
        let lock = include_str!("../../../Cargo.lock");
        let names: Vec<&str> = lock.lines().filter_map(|l| l.strip_prefix("name = \"")?.strip_suffix('"')).collect();
        assert_eq!(names.iter().filter(|n| **n == "libsqlite3-sys").count(), 1);
        // `sqlite-wasm-rs` stands in the file too, but only a browser build would use it.
        for other in ["sqlite3-sys", "sqlite3-src", "libsql-ffi", "turso_core", "limbo_core"] {
            assert!(!names.contains(&other), "{other}");
        }
    }

    #[test]
    fn a_kept_statement_is_planned_once() {
        use rusqlite::StatementStatus;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        create(&path).unwrap();
        let c = connect(&path, Role::Writer).unwrap();
        prepare(&c, Role::Writer).unwrap();
        c.execute_batch(
            "CREATE TABLE keys (id INTEGER PRIMARY KEY, user INTEGER, kind TEXT);
             CREATE UNIQUE INDEX one_page ON keys (user) WHERE kind = 'page';
             CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT);
             INSERT INTO keys VALUES (1, 1, 'page'), (2, 1, 'normal'), (3, 2, 'page');
             INSERT INTO users VALUES (1, 'a'), (2, 'b');",
        )
        .unwrap();
        let sql = "SELECT u.name FROM keys k JOIN users u ON u.id = k.user WHERE k.id = ?1";
        for id in [1, 2, 3, 1, 2, 3] {
            let mut statement = c.prepare_cached(sql).unwrap();
            let _: String = statement.query_row([id], |r| r.get(0)).unwrap();
        }
        assert_eq!(c.prepare_cached(sql).unwrap().get_status(StatementStatus::RePrepare), 0);
    }
}
