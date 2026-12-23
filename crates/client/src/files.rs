//! Files of our own on the customer's computer: readable only by their owner, never half written, and safe when two of
//! our programs use them at the same time.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use blance_common::random_base62;

/// How long a program waits for another one to finish with a small file.
const PATIENCE: Duration = Duration::from_secs(10);

/// Makes a folder and those above it. New ones can be read only by their owner.
pub fn make_folder(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

/// Options for a file that only its owner may read.
pub(crate) fn private() -> OpenOptions {
    #[cfg_attr(not(unix), allow(unused_mut, reason = "folders below the home decide about rights there"))]
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
}

/// Writes a private file in one step: another program sees the old content or the new one, also after a power cut.
pub fn write_private(path: &Path, content: &[u8]) -> io::Result<()> {
    replace(path, content, None)
}

/// Replaces a file in one step. `like` gives the permissions; without it only the owner may read the new file.
pub(crate) fn replace(path: &Path, content: &[u8], like: Option<&fs::Permissions>) -> io::Result<()> {
    let folder = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    make_folder(folder)?;
    let temporary = Temporary::beside(path);
    let mut file = private().write(true).create_new(true).open(&temporary.0)?;
    if let Some(like) = like {
        file.set_permissions(like.clone())?;
    }
    file.write_all(content)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary.0, path)?;
    std::mem::forget(temporary);
    sync_folder(folder);
    Ok(())
}

/// The file behind all links, also when the last one points to a file that is not there yet. People keep settings in a
/// folder of their own and link to them; writing must not replace the link.
pub(crate) fn behind_links(path: &Path) -> PathBuf {
    /// Systems follow about as many.
    const MOST_LINKS: usize = 40;
    let mut place = path.to_owned();
    for _ in 0..MOST_LINKS {
        if let Ok(real) = fs::canonicalize(&place) {
            return real;
        }
        match fs::read_link(&place) {
            // A relative target counts from the folder of the link.
            Ok(target) => place = place.parent().unwrap_or(Path::new("")).join(target),
            Err(_) => return place,
        }
    }
    path.to_owned()
}

/// The rights of a file as a number, where the system has them.
pub(crate) fn mode_of(rights: &fs::Permissions) -> Option<u32> {
    #[cfg(unix)]
    return Some(std::os::unix::fs::PermissionsExt::mode(rights) & 0o7777);
    #[cfg(not(unix))]
    return {
        let _ = rights;
        None
    };
}

/// The same rights with another number.
pub(crate) fn with_mode(rights: &fs::Permissions, mode: u32) -> fs::Permissions {
    #[cfg_attr(not(unix), allow(unused_mut, reason = "there is no such number"))]
    let mut rights = rights.clone();
    #[cfg(unix)]
    std::os::unix::fs::PermissionsExt::set_mode(&mut rights, mode);
    #[cfg(not(unix))]
    let _ = mode;
    rights
}

/// Makes a rename last through a power cut. Not every file system can do it, and the file itself is safe already.
pub(crate) fn sync_folder(folder: &Path) {
    #[cfg(unix)]
    let _ = File::open(folder).and_then(|f| f.sync_all());
    #[cfg(not(unix))]
    let _ = folder;
}

/// A new file that is taken away again when it does not become the real one.
pub(crate) struct Temporary(pub PathBuf);

impl Temporary {
    pub fn beside(path: &Path) -> Self {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        Self(path.with_file_name(format!(".{name}.{}", random_base62(8))))
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Reads a file of at most `most` bytes; `None` when there is none.
pub(crate) fn read_at_most(path: &Path, most: u64) -> io::Result<Option<Vec<u8>>> {
    let file = match File::open(path) {
        Ok(file) => file,
        // The second: something above it is a file, so there is nothing below it either.
        Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let mut content = Vec::new();
    file.take(most + 1).read_to_end(&mut content)?;
    if content.len() as u64 > most {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "the file is too large"));
    }
    Ok(Some(content))
}

/// Holds a lock file until it is dropped, also when the program is killed.
///
/// The lock is a file of its own and not the data: the data is replaced by renaming, and on Windows a locked file could
/// not even be read by others.
pub(crate) struct Lock(#[expect(dead_code, reason = "closing the file gives the lock back")] File);

impl Lock {
    /// Takes the lock, or gives `None` when another program or thread has it.
    pub fn try_take(path: &Path) -> io::Result<Option<Self>> {
        if let Some(folder) = path.parent() {
            make_folder(folder)?;
        }
        let file = private().read(true).write(true).create(true).truncate(false).open(path)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self(file))),
            Err(fs::TryLockError::WouldBlock) => Ok(None),
            Err(fs::TryLockError::Error(error)) => Err(error),
        }
    }

    /// Waits for the lock, ten seconds at most. For small files that nobody holds for long.
    pub fn take(path: &Path) -> io::Result<Self> {
        Self::take_within(path, PATIENCE)?
            .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "another program holds the file"))
    }

    /// Waits for the lock for this long; `None` when somebody has it all the time.
    pub fn take_within(path: &Path, patience: Duration) -> io::Result<Option<Self>> {
        let end = Instant::now() + patience;
        let mut pause = Duration::from_millis(1);
        loop {
            let lock = Self::try_take(path)?;
            if lock.is_some() || Instant::now() >= end {
                return Ok(lock);
            }
            std::thread::sleep(pause);
            pause = (pause * 2).min(Duration::from_millis(50));
        }
    }
}

/// `~/.config/blance/config.toml` instead of the full path, for sentences.
pub fn short_path(path: &Path, home: Option<&Path>) -> String {
    let text = match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) => Path::new("~").join(rest).display().to_string(),
        None => path.display().to_string(),
    };
    crate::one_line(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        std::os::unix::fs::PermissionsExt::mode(&fs::metadata(path).unwrap().permissions()) & 0o777
    }

    #[test]
    fn a_private_file_is_replaced_in_one_step_and_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a/b/c.json");
        write_private(&path, b"one").unwrap();
        write_private(&path, b"two").unwrap();
        assert_eq!(read_at_most(&path, 3).unwrap().unwrap(), b"two");
        assert!(read_at_most(&path, 2).is_err());
        assert_eq!(read_at_most(&dir.path().join("no"), 2).unwrap(), None);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        #[cfg(unix)]
        assert_eq!((mode(&path), mode(path.parent().unwrap())), (0o600, 0o700));
    }

    #[test]
    fn a_failed_write_keeps_the_old_file_and_no_rest() {
        let dir = tempfile::tempdir().unwrap();
        // A folder stands where the file should be, so the rename cannot work.
        let path = dir.path().join("x");
        fs::create_dir_all(path.join("inside")).unwrap();
        assert!(write_private(&path, b"new").is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn only_one_holder_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("l");
        let first = Lock::try_take(&path).unwrap().unwrap();
        assert!(Lock::try_take(&path).unwrap().is_none());
        drop(first);
        assert!(Lock::take(&path).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_followed_to_a_file_that_is_not_there_and_never_in_a_circle() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let home = fs::canonicalize(dir.path()).unwrap();
        symlink("two", home.join("one")).unwrap();
        symlink("real", home.join("two")).unwrap();
        assert_eq!(behind_links(&home.join("one")), home.join("real"));
        fs::write(home.join("real"), "").unwrap();
        assert_eq!(behind_links(&home.join("one")), home.join("real"));
        symlink("circle", home.join("circle")).unwrap();
        assert_eq!(behind_links(&home.join("circle")), home.join("circle"));
        assert_eq!(behind_links(&home.join("nothing")), home.join("nothing"));
    }

    #[test]
    fn paths_are_short_in_sentences() {
        let home = Path::new("/home/budi");
        assert_eq!(short_path(Path::new("/home/budi/.config/x"), Some(home)), "~/.config/x");
        assert_eq!(short_path(Path::new("/etc/x"), Some(home)), "/etc/x");
        assert_eq!(short_path(Path::new("/etc/x\u{1b}[2J"), None), "/etc/x");
    }
}
