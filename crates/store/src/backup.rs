use std::fs::{File, OpenOptions};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use blance_common::Ms;

use crate::StoreError;
use crate::connect::{Role, connect, prepare};
use crate::ledger::{Violation, check::check_at};

/// Copies the live database into a new file. Only this may ever do so: the log beside the file belongs to it, and a plain
/// copy of the file alone is torn.
///
/// The file gets its name only when it is whole and on the disk. Half a copy, left by a process that was killed, looks like
/// a whole one to whoever finds it, so until then it is called `<name>.part`; the next copy removes that.
pub(crate) fn copy(from: &Path, to: &Path) -> Result<(), StoreError> {
    if to.try_exists()? {
        return Err(StoreError::Io(format!("{} exists already, a copy never overwrites anything", to.display())));
    }
    let beside = |ending: &str| -> PathBuf {
        let mut name = to.as_os_str().to_owned();
        name.push(ending);
        name.into()
    };
    let (part, side) = (beside(".part"), beside(".part-journal"));
    remove(&part)?;
    remove(&side)?;
    let copied = write_copy(from, &part).and_then(|()| Ok(std::fs::rename(&part, to)?));
    if copied.is_err() {
        let _ = std::fs::remove_file(&part);
        return copied;
    }
    // The name of the new file is on the disk only when its folder is.
    if let Some(folder) = to.parent().filter(|folder| !folder.as_os_str().is_empty()) {
        File::open(folder)?.sync_all()?;
    }
    Ok(())
}

fn remove(path: &Path) -> Result<(), StoreError> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

fn write_copy(from: &Path, to: &Path) -> Result<(), StoreError> {
    let target = to.to_str().ok_or_else(|| StoreError::Io("the path of the copy is not readable text".to_owned()))?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(to)?;
    let c = connect(from, Role::Backup)?;
    prepare(&c, Role::Backup)?;
    c.execute("VACUUM INTO ?1", [target])?;
    File::open(to)?.sync_all()?;
    Ok(())
}

/// What is known about a file without opening it for work.
#[derive(Clone, Debug)]
pub struct Inspection {
    /// `schema_info`: version and the oldest program that can work with it.
    pub versions: Vec<(i64, String)>,
    /// What SQLite finds wrong with the file. Empty: nothing.
    pub damage: Vec<String>,
    /// What is wrong with the money. Empty: nothing.
    pub violations: Vec<Violation>,
    pub customers: u64,
    pub requests: u64,
    /// The time of the newest ledger row or request: how fresh a copy is.
    pub newest: Option<Ms>,
}

impl Inspection {
    pub const fn is_good(&self) -> bool {
        self.damage.is_empty() && self.violations.is_empty()
    }
}

/// Checks a database file, usually a copy, without changing it and without the master key.
pub fn inspect(path: impl AsRef<Path>, now: Ms) -> Result<Inspection, StoreError> {
    let path = path.as_ref();
    if !path.is_file() {
        return Err(StoreError::Missing(path.display().to_string()));
    }
    let c = connect(path, Role::Reader)?;
    prepare(&c, Role::Reader)?;
    let mut damage: Vec<String> = Vec::new();
    let mut statement = c.prepare("PRAGMA integrity_check(20)")?;
    for line in statement.query_map((), |r| r.get::<_, String>(0))? {
        damage.extend(Some(line?).filter(|line| line != "ok"));
    }
    let mut statement = c.prepare("PRAGMA foreign_key_check")?;
    for line in statement
        .query_map((), |r| Ok(format!("{} names a missing {}", r.get::<_, String>(0)?, r.get::<_, String>(2)?)))?
    {
        damage.push(line?);
    }
    let mut statement = c.prepare("SELECT version, min_app FROM schema_info ORDER BY version")?;
    let versions = statement.query_map((), |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
    let (customers, requests, newest): (i64, i64, Option<Ms>) = c.query_row(
        "SELECT (SELECT count(*) FROM users), (SELECT count(*) FROM requests),
                (SELECT max(at) FROM (SELECT max(at) AS at FROM ledger UNION ALL SELECT max(started_at) FROM requests))",
        (),
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    Ok(Inspection {
        versions,
        violations: check_at(&c, now)?,
        damage,
        customers: customers.unsigned_abs(),
        requests: requests.unsigned_abs(),
        newest,
    })
}
