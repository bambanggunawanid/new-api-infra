use std::fs::{File, OpenOptions, Permissions, TryLockError};
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::time::Duration;

use blance_common::Ms;

use crate::ctl::Ctl;
use crate::layout::Layout;
use crate::time;
use crate::trouble::{At as _, Result, Trouble};

const MAIN: &str = ".lock";
const BACKUP: &str = ".backup.lock";
/// How the regular look at the machine calls itself.
pub const WATCH: &str = "watch";
/// The longest that somebody waits for another command. `watch` may be ending an interrupted deploy.
const PATIENCE: Duration = Duration::from_mins(20);
const AGAIN: Duration = Duration::from_millis(200);

/// Only one command at a time changes the machine. The system gives the lock back when the program ends, however it ends.
#[derive(Debug)]
pub struct Lock {
    file: File,
}

impl Drop for Lock {
    fn drop(&mut self) {
        // Nobody is at work any more. After a kill the text stays, and nobody reads it, because the lock is free.
        let _ = self.file.set_len(0);
    }
}

impl Lock {
    /// For a command that changes the machine. It waits for `watch`, which looks around once a minute, and for nobody else.
    pub fn take(ctl: &Ctl, what: &str) -> Result<Self> {
        Self::patient(ctl, MAIN, what, |holder| holder.starts_with(WATCH))
    }

    /// For `watch` itself. `None`: another command is at work.
    pub fn for_watch(ctl: &Ctl) -> Result<Option<Self>> {
        Ok(Self::at(&ctl.layout, MAIN, WATCH, ctl.time.now())?.ok())
    }

    /// For work with copies: it may run while a deploy is watching. The second one waits for the first.
    pub fn backup(ctl: &Ctl, what: &str) -> Result<Self> {
        Self::patient(ctl, BACKUP, what, |_| true)
    }

    fn patient(ctl: &Ctl, name: &str, what: &str, waits_for: impl Fn(&str) -> bool) -> Result<Self> {
        let begin = ctl.time.now();
        let mut told = false;
        loop {
            let holder = match Self::at(&ctl.layout, name, what, ctl.time.now())? {
                Ok(lock) => return Ok(lock),
                Err(holder) => holder,
            };
            let waited = ctl.time.now().since(begin);
            // Without a name: it takes or gives it back at this moment, or `is_taken` looks at it.
            let patience = match holder.as_str() {
                "" => Duration::from_secs(1),
                holder if waits_for(holder) => PATIENCE,
                _ => Duration::ZERO,
            };
            if waited >= patience {
                return Err(busy(&holder));
            }
            if !told && waited > Duration::from_secs(3) {
                ctl.line(format!("  Waiting for another blancectl to finish: {holder}."));
                told = true;
            }
            ctl.time.wait(AGAIN);
        }
    }

    /// `Err`: who has it, or nothing when that is not written yet.
    fn at(layout: &Layout, name: &str, what: &str, now: Ms) -> Result<std::result::Result<Self, String>> {
        let path = layout.path(name);
        let mut options = OpenOptions::new();
        // Whoever can read the file could hold the lock and keep every deploy away.
        let file = options.read(true).write(true).create(true).truncate(false).mode(0o600).open(&path).at(&path)?;
        if file.metadata().at(&path)?.permissions().mode() & 0o077 != 0 {
            file.set_permissions(Permissions::from_mode(0o600)).at(&path)?;
        }
        match file.try_lock() {
            Ok(()) => {
                let mut lock = Self { file };
                lock.file.set_len(0).at(&path)?;
                lock.file.seek(SeekFrom::Start(0)).at(&path)?;
                lock.file.write_all(format!("{what}, since {}", time::shown(now)).as_bytes()).at(&path)?;
                Ok(Ok(lock))
            }
            Err(TryLockError::WouldBlock) => Ok(Err(text(file))),
            Err(TryLockError::Error(error)) => Err(Trouble::file(&path, &error)),
        }
    }

    /// Whether some other program changes the machine now.
    pub fn is_taken(layout: &Layout) -> bool {
        Self::holder(layout).is_some()
    }

    /// Who changes the machine now.
    pub fn holder(layout: &Layout) -> Option<String> {
        let file = File::open(layout.path(MAIN)).ok()?;
        matches!(file.try_lock(), Err(TryLockError::WouldBlock)).then(|| text(file))
    }
}

fn text(file: File) -> String {
    let mut holder = String::new();
    let _ = file.take(200).read_to_string(&mut holder);
    holder
}

pub fn busy(holder: &str) -> Trouble {
    let holder = if holder.is_empty() { "another command" } else { holder };
    Trouble::new(format!("Another blancectl is at work: {holder}."))
        .next("Wait until it is done; blancectl status shows how far it is")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::Sim;

    #[test]
    fn the_second_one_is_told_who_is_at_work() {
        let sim = Sim::new();
        let ctl = sim.ctl();
        assert!(!Lock::is_taken(&ctl.layout));
        let first = Lock::take(&ctl, "deploy").unwrap();
        assert!(Lock::is_taken(&ctl.layout));
        let begin = ctl.time.now();
        let error = Lock::take(&ctl, "up").unwrap_err();
        assert_eq!(ctl.time.now(), begin, "nobody waits for a deploy");
        assert!(error.what.starts_with("Another blancectl is at work: deploy, since 2"), "{error}");
        assert!(Lock::for_watch(&ctl).unwrap().is_none());
        drop(first);
        assert_eq!(sim.read(MAIN), "", "a name that stays would be told to the next one");
        let _deploy = Lock::take(&ctl, "deploy").unwrap();
        let _backup = Lock::backup(&ctl, "backup").unwrap();
        assert!(Lock::backup(&ctl, "backup").is_err());
    }

    /// `watch` runs every minute. Whoever orders something in that second must not be turned away.
    #[test]
    fn everybody_waits_for_the_regular_look() {
        let sim = Sim::new();
        let ctl = sim.ctl();
        let watch = Lock::for_watch(&ctl).unwrap().unwrap();
        let begin = ctl.time.now();
        let error = Lock::take(&ctl, "rollback").unwrap_err();
        assert!(ctl.time.now().since(begin) >= PATIENCE && error.what.contains("watch"), "{error}");
        assert_eq!(sim.say.text().matches("Waiting for another blancectl").count(), 1);
        drop(watch);
        Lock::take(&ctl, "rollback").unwrap();
    }

    #[test]
    fn nobody_but_root_can_hold_it() {
        let sim = Sim::new();
        std::fs::write(sim.path(MAIN), "").unwrap();
        std::fs::set_permissions(sim.path(MAIN), Permissions::from_mode(0o644)).unwrap();
        let _lock = Lock::take(&sim.ctl(), "deploy").unwrap();
        let mode = std::fs::metadata(sim.path(MAIN)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
