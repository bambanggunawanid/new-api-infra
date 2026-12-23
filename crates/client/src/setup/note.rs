use std::fs;
use std::path::{Path, PathBuf};

use data_encoding::HEXLOWER;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::jsonc::Jsonc;
use super::{SetupError, Tool, toml, yaml};
use crate::files::read_at_most;
use crate::places::Places;

/// Settings that a person writes are much smaller.
pub(super) const LARGEST: u64 = 4 * 1024 * 1024;

/// What we remember about a change to one file, to take it back. It lies in our own settings folder.
#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Note {
    pub path: PathBuf,
    /// Checksum of the file that we wrote.
    pub after: String,
    /// The file as it was without our entries. `None`: there was no file.
    pub before: Option<Copy>,
    pub entries: Vec<Entry>,
    /// Objects and tables that we made.
    pub made: Vec<Vec<String>>,
    /// Lines that were added to a YAML file.
    pub block: Option<String>,
    /// The rights that the file had before we closed it to others, because of a key in it.
    pub mode: Option<u32>,
    /// The note of the set-up before this one. It is the true one when we were cut off before the file was written.
    pub earlier: Option<Box<Self>>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Copy {
    pub path: PathBuf,
    pub sha256: String,
}

impl Copy {
    /// The text, when nobody has changed the copy.
    pub fn text(&self) -> Option<String> {
        let raw = read_at_most(&self.path, LARGEST).ok()??;
        String::from_utf8(raw).ok().filter(|text| sha256(text) == self.sha256)
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Entry {
    pub path: Vec<String>,
    pub old: Option<String>,
    pub new: String,
}

pub(super) fn sha256(text: &str) -> String {
    HEXLOWER.encode(&Sha256::digest(text.as_bytes()))
}

/// The folder with all notes.
pub(super) fn folder(places: &Places) -> PathBuf {
    places.config.join("setup")
}

/// One tool can have several settings files, for example with `CLAUDE_CONFIG_DIR`. Each has a note of its own.
pub(super) fn place(tool: Tool, path: &Path, places: &Places) -> PathBuf {
    let sum = sha256(&path.to_string_lossy());
    folder(places).join(format!("{}-{}.json", tool.id(), &sum[..16]))
}

/// All notes about a tool. A damaged one counts as none.
pub(super) fn all(tool: Tool, places: &Places) -> Vec<(PathBuf, Note)> {
    let begin = format!("{}-", tool.id());
    let entries = fs::read_dir(folder(places)).into_iter().flatten().flatten();
    let ours = entries.filter(|e| {
        let name = e.file_name();
        name.to_str().and_then(|n| n.strip_prefix(&begin)?.strip_suffix(".json")).is_some_and(|sum| sum.len() == 16)
    });
    let mut found: Vec<_> = ours.filter_map(|e| Some((e.path(), read(&e.path())?))).collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

/// The note about this settings file.
pub(super) fn of(tool: Tool, path: &Path, places: &Places) -> Option<Note> {
    read(&place(tool, path, places)).filter(|note| note.path == path)
}

fn read(place: &Path) -> Option<Note> {
    serde_json::from_slice(&read_at_most(place, LARGEST).ok()??).ok()
}

impl Note {
    /// This note or the one before it, whichever describes the file as it is now.
    pub fn in_force(mut self, tool: Tool, now: &str) -> Self {
        let Some(earlier) = self.earlier.take() else { return self };
        let sum = sha256(now);
        if sum == self.after {
            return self;
        }
        // Somebody may have changed the file as well: then the one of which more is still there.
        let left = |note: &Self| note.take_out(tool, now).map_or(usize::MAX, |(_, left)| left.len());
        if sum == earlier.after || left(&earlier) < left(&self) { *earlier } else { self }
    }

    /// The text without our entries, and the names of those that somebody has changed since.
    pub fn take_out(&self, tool: Tool, text: &str) -> Result<(String, Vec<String>), SetupError> {
        if let Some(block) = &self.block {
            return Ok(match yaml::remove(text, block) {
                Some(new) => (new, Vec::new()),
                None => (text.to_owned(), vec!["models".to_owned()]),
            });
        }
        if tool == Tool::Codex { self.take_out_of_toml(text) } else { self.take_out_of_json(text) }
    }

    fn take_out_of_toml(&self, text: &str) -> Result<(String, Vec<String>), SetupError> {
        let mut left = Vec::new();
        let mut all = toml::parse(text)?;
        for entry in self.entries.iter().rev() {
            match toml::get(&all, &entry.path) {
                Some(now) if now == entry.new => toml::restore(&mut all, &entry.path, entry.old.as_deref()),
                Some(now) if entry.is_as_before(&now) => {}
                Some(_) => left.push(entry.path.join(".")),
                None => {}
            }
        }
        for made in self.made.iter().rev() {
            toml::prune(&mut all, made);
        }
        Ok((toml::text(&all, text), left))
    }

    fn take_out_of_json(&self, text: &str) -> Result<(String, Vec<String>), SetupError> {
        let mut left = Vec::new();
        let mut all = Jsonc::parse(text)?;
        for entry in self.entries.iter().rev() {
            match (all.get(&entry.path)?, &entry.old) {
                (Some(now), Some(old)) if now == entry.new => all.restore(&entry.path, old)?,
                (Some(now), None) if now == entry.new => all.remove(&entry.path)?,
                (Some(now), _) if entry.is_as_before(&now) => {}
                (Some(_), _) => left.push(entry.path.join(".")),
                (None, _) => {}
            }
        }
        for made in self.made.iter().rev() {
            // From the inside out, as far as nothing else was put in.
            for depth in (made.len()..=self.innermost(made)).rev() {
                let inside = self.entries.iter().find(|e| e.path.starts_with(made));
                if let Some(path) = inside.and_then(|e| e.path.get(..depth))
                    && all.is_empty_object(path)?
                {
                    all.remove(path)?;
                }
            }
        }
        Ok((all.into_text(), left))
    }

    /// The depth of the innermost object above an entry that begins with this path.
    fn innermost(&self, made: &[String]) -> usize {
        let inside = self.entries.iter().filter(|e| e.path.starts_with(made));
        inside.map(|e| e.path.len().saturating_sub(1)).max().unwrap_or(made.len()).max(made.len())
    }
}

impl Entry {
    fn is_as_before(&self, now: &str) -> bool {
        self.old.as_deref() == Some(now)
    }
}
