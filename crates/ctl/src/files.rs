use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Read as _, Seek as _, SeekFrom, Write as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _, chown};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use blance_common::Ms;

use crate::trouble::{At as _, Result, Trouble};

/// Owner, group and mode of a file or folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Own {
    pub uid: u32,
    pub gid: u32,
    pub mode: u32,
}

impl Own {
    pub const fn new(uid: u32, gid: u32, mode: u32) -> Self {
        Self { uid, gid, mode }
    }

    /// Only root can read it.
    pub const SECRET: Self = Self::new(0, 0, 0o400);
    /// Only root can write it, everybody can read it.
    pub const PLAIN: Self = Self::new(0, 0, 0o644);
    pub const FOLDER: Self = Self::new(0, 0, 0o755);
    pub const PRIVATE_FOLDER: Self = Self::new(0, 0, 0o700);
}

/// What is known about a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Meta {
    pub size: u64,
    pub modified: Ms,
    pub folder: bool,
    pub own: Own,
}

/// One entry of a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub meta: Meta,
}

/// Room on a disk, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Space {
    pub total: u64,
    pub free: u64,
}

impl Space {
    pub fn free_percent(self) -> u64 {
        if self.total == 0 {
            return 0;
        }
        u64::try_from(u128::from(self.free) * 100 / u128::from(self.total)).unwrap_or(0)
    }
}

/// The files of this machine. A write is whole or did not happen: a new file next to the old one, flushed, then renamed.
pub trait Files {
    fn read(&self, path: &Path) -> Result<Option<Vec<u8>>>;
    fn write(&self, path: &Path, bytes: &[u8], own: Own) -> Result<()>;
    /// Makes the folder and those above it, and sets owner and mode of the last one.
    fn folder(&self, path: &Path, own: Own) -> Result<()>;
    fn own(&self, path: &Path, own: Own) -> Result<()>;
    fn rename(&self, from: &Path, to: &Path) -> Result<()>;
    /// Removes a file or a folder with everything in it. Nothing there is fine.
    fn remove(&self, path: &Path) -> Result<()>;
    fn list(&self, folder: &Path) -> Result<Vec<Entry>>;
    fn meta(&self, path: &Path) -> Result<Option<Meta>>;
    fn space(&self, path: &Path) -> Result<Space>;
    /// The end of a file, from the start of a line. Logs can be larger than memory.
    fn tail(&self, path: &Path, most: u64) -> Result<String>;
    /// Unpacks a tar file into a new folder that belongs to root.
    fn unpack(&self, tar: &Path, to: &Path) -> Result<()>;

    fn text(&self, path: &Path) -> Result<Option<String>> {
        Ok(self.read(path)?.map(|bytes| String::from_utf8_lossy(&bytes).into_owned()))
    }

    fn exists(&self, path: &Path) -> bool {
        matches!(self.meta(path), Ok(Some(_)))
    }
}

/// The real file system.
#[derive(Clone, Copy, Debug)]
pub struct Disk {
    /// Off only in tests that do not run as root.
    pub owners: bool,
}

impl Default for Disk {
    fn default() -> Self {
        Self { owners: true }
    }
}

impl Disk {
    fn settle(self, path: &Path, own: Own) -> Result<()> {
        if self.owners {
            chown(path, Some(own.uid), Some(own.gid)).at(path)?;
        }
        fs::set_permissions(path, fs::Permissions::from_mode(own.mode)).at(path)
    }
}

impl Files for Disk {
    fn read(&self, path: &Path) -> Result<Option<Vec<u8>>> {
        match fs::read(path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(Trouble::file(path, &error)),
        }
    }

    fn write(&self, path: &Path, bytes: &[u8], own: Own) -> Result<()> {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let part = path.with_file_name(format!(".{name}.new"));
        let _ = fs::remove_file(&part);
        // The file is private from its first moment, so a secret is never readable while it is being written.
        let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&part).at(&part)?;
        file.write_all(bytes).at(&part)?;
        self.settle(&part, own)?;
        file.sync_all().at(&part)?;
        fs::rename(&part, path).at(path)?;
        flush_folder(path)
    }

    fn folder(&self, path: &Path, own: Own) -> Result<()> {
        fs::create_dir_all(path).at(path)?;
        self.settle(path, own)
    }

    fn own(&self, path: &Path, own: Own) -> Result<()> {
        self.settle(path, own)
    }

    fn rename(&self, from: &Path, to: &Path) -> Result<()> {
        fs::rename(from, to).at(from)?;
        flush_folder(to)
    }

    fn remove(&self, path: &Path) -> Result<()> {
        let result = match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_dir() => fs::remove_dir_all(path),
            Ok(_) => fs::remove_file(path),
            Err(error) => Err(error),
        };
        match result {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(Trouble::file(path, &error)),
            _ => Ok(()),
        }
    }

    fn list(&self, folder: &Path) -> Result<Vec<Entry>> {
        let entries = match fs::read_dir(folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(Trouble::file(folder, &error)),
        };
        let mut found = Vec::new();
        for entry in entries {
            let entry = entry.at(folder)?;
            let path = entry.path();
            if let Some(meta) = self.meta(&path)? {
                found.push(Entry { name: entry.file_name().to_string_lossy().into_owned(), path, meta });
            }
        }
        found.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(found)
    }

    fn meta(&self, path: &Path) -> Result<Option<Meta>> {
        match fs::symlink_metadata(path) {
            Ok(meta) => Ok(Some(Meta {
                size: meta.len(),
                modified: Ms::new(
                    meta.modified()
                        .ok()
                        .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
                        .and_then(|age| i64::try_from(age.as_millis()).ok())
                        .unwrap_or(0),
                ),
                folder: meta.is_dir(),
                own: Own::new(meta.uid(), meta.gid(), meta.mode() & 0o7777),
            })),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(Trouble::file(path, &error)),
        }
    }

    fn space(&self, path: &Path) -> Result<Space> {
        let stat = rustix::fs::statvfs(path).map_err(|error| Trouble::file(path, &error.into()))?;
        Ok(Space {
            total: stat.f_blocks.saturating_mul(stat.f_frsize),
            free: stat.f_bavail.saturating_mul(stat.f_frsize),
        })
    }

    fn tail(&self, path: &Path, most: u64) -> Result<String> {
        let mut file = fs::File::open(path).at(path)?;
        let size = file.metadata().at(path)?.len();
        let start = size.saturating_sub(most);
        file.seek(SeekFrom::Start(start)).at(path)?;
        let mut bytes = Vec::new();
        file.take(most).read_to_end(&mut bytes).at(path)?;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        // The first line is cut in the middle, unless this is the whole file.
        Ok(if start == 0 { text } else { text.split_once('\n').map(|(_, rest)| rest.to_owned()).unwrap_or_default() })
    }

    fn unpack(&self, tar: &Path, to: &Path) -> Result<()> {
        self.folder(to, Own::FOLDER)?;
        let mut archive = tar::Archive::new(fs::File::open(tar).at(tar)?);
        archive.set_preserve_ownerships(false);
        // It never leaves the folder: the library refuses paths and links that point outside.
        archive.unpack(to).at(to)
    }
}

/// A rename is only on the disk once its folder is.
fn flush_folder(path: &Path) -> Result<()> {
    let folder = path.parent().unwrap_or(path);
    fs::File::open(folder).and_then(|f| f.sync_all()).at(folder)
}

/// `1.4 GB`
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} bytes");
    }
    let mut tenths = bytes / 100;
    let mut unit = 0;
    while tenths >= 10_000 && unit + 1 < UNITS.len() {
        tenths /= 1000;
        unit += 1;
    }
    format!("{}.{} {}", tenths / 10, tenths % 10, UNITS[unit])
}

#[cfg(test)]
mod tests {
    use super::*;

    const HERE: Disk = Disk { owners: false };

    #[test]
    fn a_write_replaces_the_whole_file_and_leaves_no_rest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        HERE.write(&path, b"one", Own::SECRET).unwrap();
        HERE.write(&path, b"two", Own::SECRET).unwrap();
        assert_eq!(HERE.read(&path).unwrap().unwrap(), b"two");
        let entries = HERE.list(dir.path()).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].meta.own.mode, 0o400);
    }

    #[test]
    fn nothing_there_is_no_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x/y");
        assert_eq!(HERE.read(&path).unwrap(), None);
        assert_eq!(HERE.meta(&path).unwrap(), None);
        assert!(HERE.list(&path).unwrap().is_empty());
        HERE.remove(&path).unwrap();
        HERE.folder(&path, Own::PRIVATE_FOLDER).unwrap();
        HERE.remove(&dir.path().join("x")).unwrap();
        assert!(!HERE.exists(&path));
        assert!(HERE.space(dir.path()).unwrap().total > 0);
    }

    #[test]
    fn the_end_of_a_log_begins_with_a_whole_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("log");
        HERE.write(&path, b"one\ntwo\nthree\n", Own::PLAIN).unwrap();
        assert_eq!(HERE.tail(&path, 100).unwrap(), "one\ntwo\nthree\n");
        assert_eq!(HERE.tail(&path, 8).unwrap(), "three\n");
    }

    #[test]
    fn sizes_are_readable() {
        assert_eq!(size(999), "999 bytes");
        assert_eq!(size(1500), "1.5 KB");
        assert_eq!(size(21_400_000), "21.4 MB");
        assert_eq!(size(1_400_000_000), "1.4 GB");
    }
}
