//! `/journal/closed.jsonl`: what was closed stays closed, also after an older copy of the database came back
//! (35-security.md 10). One line each, nothing personal. `blancectl` copies the file away; no restore ever overwrites it.

use std::fs::{File, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::{FileExt as _, OpenOptionsExt as _};
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use blance_store::Store;
use blance_store::journal::Closed;

/// The open file. The database hands lines over again until they are on the disk.
struct Journal(Mutex<File>);

impl Journal {
    fn open(path: &Path) -> io::Result<Self> {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let mut options = OpenOptions::new();
        options.create(true).append(true).read(true).mode(0o640);
        Ok(Self(Mutex::new(options.open(path)?)))
    }

    /// One write for all lines: two servers may append at once, and then no line stands inside another.
    fn append(&self, lines: &[Closed]) -> io::Result<()> {
        let mut text: String = lines.iter().map(|closed| closed.line() + "\n").collect();
        let mut file = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // A machine that stopped, or a disk that was full, left half a line: from an earlier server, from the other one or
        // from this one a moment ago. The next line must not be glued to it.
        if !ends_with_a_line(&file)? {
            text.insert(0, '\n');
        }
        file.write_all(text.as_bytes())?;
        file.sync_data()
    }
}

fn ends_with_a_line(file: &File) -> io::Result<bool> {
    let Some(end) = file.metadata()?.len().checked_sub(1) else { return Ok(true) };
    let mut last = [0];
    file.read_exact_at(&mut last, end)?;
    Ok(&last == b"\n")
}

/// Writes down everything that is closed from now on, and what an earlier server could not.
pub fn keep(store: &Store, path: &Path) -> io::Result<()> {
    let journal = Journal::open(path)?;
    store.on_closed(move |lines| journal.append(lines));
    Ok(())
}

/// All lines. A file that is not there has none.
pub fn read(path: &Path) -> io::Result<Vec<String>> {
    match std::fs::read(path) {
        // Half a line, from a machine that lost its power, may end in the middle of a character.
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes);
            Ok(text.lines().filter(|line| !line.trim().is_empty()).map(str::to_owned).collect())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use blance_common::Ms;
    use blance_store::journal::ClosedKind;

    use super::*;

    #[test]
    fn security_10_half_a_line_never_spoils_the_next_one() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("journal/closed.jsonl");
        assert!(read(&path).unwrap().is_empty());
        let closed = |id: &str| Closed { at: Ms::new(1), kind: ClosedKind::KeyDeleted, id: id.to_owned() };
        Journal::open(&path).unwrap().append(&[closed("key_1"), closed("key_2")]).unwrap();
        let whole = std::fs::read(&path).unwrap();
        std::fs::write(&path, &whole[..whole.len() - 9]).unwrap();
        let journal = Journal::open(&path).unwrap();
        journal.append(&[closed("key_3")]).unwrap();
        // The disk was full in the middle of a line, and the file was open all the time.
        let mut other = OpenOptions::new().append(true).open(&path).unwrap();
        other.write_all(&whole[..30]).unwrap();
        journal.append(&[closed("key_4")]).unwrap();
        other.write_all(b"\n\n").unwrap();
        assert_eq!(read(&path).unwrap().len(), 5, "three whole lines and two halves");
        let ids: Vec<String> = read(&path).unwrap().iter().filter_map(|l| Closed::parse(l)).map(|c| c.id).collect();
        assert_eq!(ids, ["key_1", "key_3", "key_4"]);
    }
}
