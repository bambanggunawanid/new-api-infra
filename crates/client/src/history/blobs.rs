use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use blance_common::Ms;
use serde::{Deserialize, Serialize};

use super::HistoryError;
use crate::attach::{Attachment, LARGEST_PDF};
use crate::files::{read_at_most, write_private};
use crate::text::short_line;

/// A copy that is younger may belong to a question that somebody is just typing.
const YOUNG: Duration = Duration::from_secs(24 * 60 * 60);

/// A file that went along with a question. The content lies once in the folder `files`, under its checksum.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRef {
    pub name: String,
    pub sha256: String,
    pub bytes: u64,
    pub mime: String,
}

impl FileRef {
    pub(super) fn cleaned(&self) -> Self {
        let line = |text: &str| short_line(text, 120);
        Self { name: line(&self.name), sha256: line(&self.sha256), bytes: self.bytes, mime: line(&self.mime) }
    }

    /// A checksum from a file is only a text until it looks like one.
    fn has_checksum(&self) -> bool {
        self.sha256.len() == 64 && self.sha256.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    }
}

/// The folder `files`.
pub(super) struct Blobs(pub PathBuf);

impl Blobs {
    pub fn keep(&self, file: &Attachment, now: Ms) -> Result<FileRef, HistoryError> {
        let path = self.0.join(&file.sha256);
        // The same content again: only its age is made new, so that a clean-up does not take it.
        let touch = || {
            let kept = std::fs::File::options().write(true).open(&path)?;
            if kept.metadata()?.len() != file.bytes.len() as u64 {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
            kept.set_modified(time(now))
        };
        if touch().is_err() {
            write_private(&path, &file.bytes)?;
            // By the same clock that the clean-up asks.
            let _ = touch();
        }
        Ok(FileRef {
            name: file.name.clone(),
            sha256: file.sha256.clone(),
            bytes: file.bytes.len() as u64,
            mime: file.mime.to_owned(),
        })
    }

    /// The content, when it is still there and still the same.
    pub fn load(&self, file: &FileRef) -> Option<Attachment> {
        if !file.has_checksum() {
            return None;
        }
        let bytes = read_at_most(&self.0.join(&file.sha256), LARGEST_PDF).ok()??;
        Attachment::from_bytes(&file.name, bytes).ok().filter(|found| found.sha256 == file.sha256)
    }

    /// Removes copies that no conversation uses. `sure` are those of a conversation that was just deleted: they go at
    /// once. Others go when they are a day old.
    pub fn sweep(&self, used: &HashSet<String>, sure: &HashSet<String>, now: Ms) {
        let Ok(folder) = std::fs::read_dir(&self.0) else { return };
        for entry in folder.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if used.contains(&name) || !(sure.contains(&name) || is_old(&entry.path(), now)) {
                continue;
            }
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn is_old(path: &Path, now: Ms) -> bool {
    let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let modified = modified.and_then(|at| at.duration_since(UNIX_EPOCH).ok());
    modified.is_some_and(|at| {
        let at = Ms::new(i64::try_from(at.as_millis()).unwrap_or(i64::MAX));
        now.since(at) > YOUNG
    })
}

fn time(at: Ms) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(u64::try_from(at.get()).unwrap_or(0))
}
