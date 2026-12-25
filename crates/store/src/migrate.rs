use blance_common::Ms;
use blance_vault::{DataKey, Masters, Vault};
use rusqlite::Connection;

use crate::{StoreError, ring};

/// One step of the schema.
pub(crate) struct Migration {
    version: i64,
    /// The oldest program that can still work with a database after this step. A step only adds; what it makes useless
    /// goes in a later release, so this is usually the version before.
    min_app: &'static str,
    sql: &'static str,
}

const ALL: &[Migration] =
    &[Migration { version: 1, min_app: "0.1.0", sql: include_str!("../migrations/0001_init.sql") }];

/// The version of this program, as `schema_info.min_app` compares it.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// What has to be done before this program can use a database.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Need {
    /// The file is empty.
    Everything,
    Upgrade,
    Nothing,
}

/// Looks without changing anything. Refuses a database that is too new for this program.
pub(crate) fn look(c: &Connection) -> Result<Need, StoreError> {
    look_as(c, APP_VERSION, ALL)
}

fn look_as(c: &Connection, app: &str, known: &[Migration]) -> Result<Need, StoreError> {
    let tables: i64 = c.query_row("SELECT count(*) FROM sqlite_schema", (), |r| r.get(0))?;
    if tables == 0 {
        return Ok(Need::Everything);
    }
    let ours: bool = c.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'schema_info')",
        (),
        |r| r.get(0),
    )?;
    if !ours {
        return Err(StoreError::Unreadable("the file: it is the database of another program".to_owned()));
    }
    let mut statement = c.prepare("SELECT version, min_app FROM schema_info ORDER BY version")?;
    let applied: Vec<(i64, String)> =
        statement.query_map((), |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
    for (_, needs) in &applied {
        if numbers(app) < numbers(needs) {
            return Err(StoreError::TooOld { needs: needs.clone() });
        }
    }
    let missing = known.iter().any(|m| applied.iter().all(|(version, _)| *version != m.version));
    Ok(if missing { Need::Upgrade } else { Need::Nothing })
}

/// The steps that [`run`] would take. Refuses what [`look`] refuses.
pub(crate) fn waiting(c: &Connection) -> Result<Vec<i64>, StoreError> {
    if look(c)? == Need::Everything {
        return Ok(ALL.iter().map(|step| step.version).collect());
    }
    let mut statement = c.prepare("SELECT version FROM schema_info")?;
    let applied: Vec<i64> = statement.query_map((), |r| r.get(0))?.collect::<Result<_, _>>()?;
    Ok(ALL.iter().map(|step| step.version).filter(|version| !applied.contains(version)).collect())
}

/// Brings the schema up to date and makes the first data keys, all in one transaction. Two servers that start together
/// take turns at the write lock, and the second one finds nothing left to do.
pub(crate) fn run(c: &Connection, masters: &Masters, now: Ms) -> Result<(), StoreError> {
    run_as(c, APP_VERSION, ALL, masters, now)
}

fn run_as(c: &Connection, app: &str, known: &[Migration], masters: &Masters, now: Ms) -> Result<(), StoreError> {
    let tx = rusqlite::Transaction::new_unchecked(c, rusqlite::TransactionBehavior::Immediate)?;
    if look_as(&tx, app, known)? != Need::Nothing {
        for step in known {
            let done: bool = tx
                .query_row("SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE name = 'schema_info')", (), |r| r.get(0))
                .and_then(|table: bool| {
                    if !table {
                        return Ok(false);
                    }
                    let sql = "SELECT EXISTS (SELECT 1 FROM schema_info WHERE version = ?1)";
                    tx.query_row(sql, [step.version], |r| r.get(0))
                })?;
            if !done {
                tx.execute_batch(step.sql)?;
                tx.execute(
                    "INSERT INTO schema_info (version, min_app, applied_at) VALUES (?1, ?2, ?3)",
                    (step.version, step.min_app, now),
                )?;
                tracing::info!(version = step.version, "the database was upgraded");
            }
        }
    }
    let keys = ring::rows(&tx)?;
    if keys.is_empty() {
        for key in DataKey::first_set(masters) {
            ring::insert(&tx, &key, now)?;
        }
    } else {
        // Another server may have made them a moment ago, with a master key that is not ours.
        Vault::open(&keys, masters)?;
    }
    tx.commit()?;
    Ok(())
}

/// `1.4.2` as numbers. Whatever follows a `-` or `+` does not count.
fn numbers(version: &str) -> [u64; 3] {
    let core = version.split(['-', '+']).next().unwrap_or_default();
    let mut parts = core.split('.').map(|part| part.parse().unwrap_or(0));
    [parts.next().unwrap_or(0), parts.next().unwrap_or(0), parts.next().unwrap_or(0)]
}

#[cfg(test)]
mod tests {
    use blance_vault::Master;

    use super::*;

    const NOW: Ms = Ms::new(1_798_009_200_000);
    const NEXT: Migration = Migration { version: 2, min_app: "0.1.0", sql: "ALTER TABLE users ADD COLUMN pet TEXT" };
    const LATER: Migration = Migration { version: 3, min_app: "0.3.0", sql: "ALTER TABLE users DROP COLUMN pet" };

    fn first() -> Migration {
        Migration { version: ALL[0].version, min_app: ALL[0].min_app, sql: ALL[0].sql }
    }

    fn masters() -> Masters {
        Masters::new(Master::new(1, [1; 32]), Vec::new())
    }

    fn versions(c: &Connection) -> Vec<(i64, String)> {
        let mut statement = c.prepare("SELECT version, min_app FROM schema_info ORDER BY version").unwrap();
        statement.query_map((), |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect()
    }

    #[test]
    fn server_3_an_empty_file_gets_the_schema_and_its_keys_once() {
        let c = Connection::open_in_memory().unwrap();
        assert_eq!(look(&c).unwrap(), Need::Everything);
        run(&c, &masters(), NOW).unwrap();
        assert_eq!(look(&c).unwrap(), Need::Nothing);
        let keys = ring::rows(&c).unwrap();
        assert_eq!(keys.len(), Purpose::ALL.len());
        run(&c, &masters(), NOW).unwrap();
        assert_eq!(ring::rows(&c).unwrap(), keys, "a second start makes no new keys");
        assert_eq!(versions(&c), [(1, "0.1.0".to_owned())]);
    }

    #[test]
    fn server_3_later_steps_are_added_and_older_programs_go_on_while_they_can() {
        let c = Connection::open_in_memory().unwrap();
        run_as(&c, "0.1.0", &[first()], &masters(), NOW).unwrap();
        assert_eq!(look_as(&c, "0.2.0", &[first(), NEXT]).unwrap(), Need::Upgrade);
        run_as(&c, "0.2.0", &[first(), NEXT], &masters(), NOW).unwrap();
        // The program before knows nothing of step 2 and may go on: it is still the older server of a deploy.
        assert_eq!(look_as(&c, "0.1.0", &[first()]).unwrap(), Need::Nothing);
        run_as(&c, "0.3.0", &[first(), NEXT, LATER], &masters(), NOW).unwrap();
        let error = look_as(&c, "0.2.9", &[first(), NEXT]).unwrap_err();
        assert_eq!(error.to_string(), "This database needs version 0.3.0 or newer. Nothing was changed.");
        assert!(run_as(&c, "0.2.9", &[first(), NEXT], &masters(), NOW).is_err());
        assert_eq!(versions(&c).len(), 3);
    }

    #[test]
    fn a_step_that_fails_leaves_nothing_behind() {
        let c = Connection::open_in_memory().unwrap();
        run_as(&c, "0.1.0", &[first()], &masters(), NOW).unwrap();
        let broken = Migration { version: 2, min_app: "0.1.0", sql: "CREATE TABLE extra (a); SELECT * FROM nowhere;" };
        assert!(run_as(&c, "0.2.0", &[first(), broken], &masters(), NOW).is_err());
        assert_eq!(versions(&c).len(), 1);
        assert!(c.prepare("SELECT * FROM extra").is_err());
    }

    #[test]
    fn the_database_of_another_program_is_not_touched() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE tokens (id)").unwrap();
        assert!(matches!(look(&c), Err(StoreError::Unreadable(_))));
        assert!(run(&c, &masters(), NOW).is_err());
    }

    #[test]
    fn versions_are_compared_as_numbers() {
        assert!(numbers("0.10.0") > numbers("0.9.9"));
        assert!(numbers("1.0.0") > numbers("0.99.0"));
        assert_eq!(numbers("1.2.3-rc.1"), [1, 2, 3]);
        assert_eq!(numbers("1.2"), [1, 2, 0]);
    }

    use blance_vault::Purpose;
}
