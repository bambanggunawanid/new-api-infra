use std::fs;
use std::path::{Path, PathBuf};

use blance_common::{Clock, Ms, Zone};
use data_encoding::HEXLOWER;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::diff::{DiffLine, diff};
use super::files::settings_file;
use super::jsonc::Jsonc;
use super::tools::Change;
use super::{Facts, Plan, SetupError, Tool, toml, yaml};
use crate::files::{Lock, private, read_at_most, replace, sync_folder, write_private};
use crate::places::{Places, System, Vars};

/// Settings that a person writes are much smaller.
const LARGEST: u64 = 4 * 1024 * 1024;

/// A change to the settings of a tool, worked out but not written.
pub struct Edit {
    pub tool: Tool,
    /// The real file, behind any link.
    pub path: PathBuf,
    /// For sentences: `~/.claude/settings.json`.
    pub shown: String,
    /// What the customer should know before saying yes.
    pub warnings: Vec<String>,
    old: Option<String>,
    new: String,
    secret: blance_common::Secret<String>,
    note: Note,
    note_path: PathBuf,
}

impl std::fmt::Debug for Edit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Edit").field("tool", &self.tool).field("path", &self.path).finish_non_exhaustive()
    }
}

/// What was written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    pub path: PathBuf,
    /// The copy of the old file. `None`: there was no file.
    pub copy: Option<PathBuf>,
}

/// How a change was taken back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Undone {
    /// The file is as before, byte for byte.
    Exactly,
    /// There was no file before, so there is none now.
    Deleted,
    /// Somebody has changed the file since. Only our entries were taken out.
    OurEntries {
        /// Entries that say something else now, and stay.
        left: Vec<String>,
    },
}

/// What we remember about a change, to take it back. It lies in our own settings folder.
#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Note {
    path: PathBuf,
    /// Checksum of the file that we wrote.
    after: String,
    /// Known only when the file came straight from a state without our entries.
    before: Option<Before>,
    entries: Vec<Entry>,
    /// Objects and tables that we made.
    made: Vec<Vec<String>>,
    /// Lines that were added to a YAML file.
    block: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Before {
    /// `None`: there was no file.
    copy: Option<Copy>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Copy {
    path: PathBuf,
    sha256: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    path: Vec<String>,
    old: Option<String>,
    new: String,
}

fn sha256(text: &str) -> String {
    HEXLOWER.encode(&Sha256::digest(text.as_bytes()))
}

fn note_path(tool: Tool, places: &Places) -> PathBuf {
    places.config.join("setup").join(format!("{}.json", tool.id()))
}

/// What we remember about a tool. A damaged note counts as none.
pub(super) fn note_of(tool: Tool, places: &Places) -> Option<Note> {
    let raw = read_at_most(&note_path(tool, places), LARGEST).ok()??;
    serde_json::from_slice(&raw).ok()
}

pub(super) fn plan(
    tool: Tool,
    change: Change,
    facts: &Facts,
    vars: &Vars,
    places: &Places,
) -> Result<Plan, SetupError> {
    let path = settings_file(tool, vars, &places.home, System::this()).ok_or(SetupError::NotSetUp(tool.name()))?;
    // People keep these files in a folder of their own and link to them. The link must stay a link.
    let path = fs::canonicalize(&path).unwrap_or(path);
    let shown = places.short(&path);
    let old = read_text(&path, &shown)?;
    let earlier = note_of(tool, places).filter(|note| note.path == path);

    // An earlier change of ours is taken out first, so a second run never stacks up.
    let (base, _) = match (&earlier, &old) {
        (Some(note), Some(old)) => take_out(tool, old, note)?,
        _ => (old.clone().unwrap_or_default(), Vec::new()),
    };
    let mut note = Note { path: path.clone(), ..Note::default() };
    let new = match change {
        Change::Json(entries) => {
            let mut all = Jsonc::parse(&base)?;
            for (at, value) in entries {
                let before = all.get(&at)?;
                note.made.extend(all.set(&at, &value)?);
                let now = all.get(&at)?.unwrap_or_default();
                note.entries.push(Entry { path: at, old: before, new: now });
            }
            all.into_text()
        }
        Change::Toml(entries) => {
            let mut all = toml::parse(&base)?;
            for (at, value) in &entries {
                note.entries.push(Entry { path: at.clone(), old: toml::get(&all, at), new: String::new() });
                note.made.extend(toml::set(&mut all, at, value)?);
            }
            for entry in &mut note.entries {
                entry.new = toml::get(&all, &entry.path).unwrap_or_default();
            }
            all.to_string()
        }
        Change::Yaml(fields) => {
            let (new, block) = yaml::add(&base, &fields)?;
            note.block = Some(block);
            new
        }
    };
    if old.as_deref() == Some(new.as_str()) {
        return Ok(Plan::Nothing(path));
    }
    note.after = sha256(&new);
    note.before = match (earlier, &old) {
        (None, None) => Some(Before { copy: None }),
        // The place of the copy is known when it is made.
        (None, Some(_)) => Some(Before { copy: Some(Copy { path: PathBuf::new(), sha256: String::new() }) }),
        (Some(earlier), Some(old)) if earlier.after == sha256(old) => earlier.before,
        // The file is gone: this is a first time again.
        (Some(_), None) => Some(Before { copy: None }),
        (Some(_), Some(_)) => None,
    };
    let warnings = warnings(tool, &base, vars);
    let note_path = note_path(tool, places);
    let secret = facts.key.clone();
    Ok(Plan::Edit(Box::new(Edit { tool, path, shown, warnings, old, new, secret, note, note_path })))
}

fn read_text(path: &Path, shown: &str) -> Result<Option<String>, SetupError> {
    let raw = match read_at_most(path, LARGEST) {
        Ok(Some(raw)) => raw,
        Ok(None) => return Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::InvalidData => {
            return Err(SetupError::NotReadable(shown.to_owned()));
        }
        Err(error) => return Err(trouble(shown, &error)),
    };
    String::from_utf8(raw).map(Some).map_err(|_| SetupError::NotReadable(shown.to_owned()))
}

fn trouble(shown: &str, error: &std::io::Error) -> SetupError {
    SetupError::Files { path: shown.to_owned(), why: crate::one_line(&error.to_string()) }
}

/// Things that would keep the change from working.
fn warnings(tool: Tool, text: &str, vars: &Vars) -> Vec<String> {
    let mut out = Vec::new();
    if tool == Tool::ClaudeCode {
        for name in ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"] {
            let in_file = Jsonc::parse(text)
                .and_then(|all| all.get(&["env".to_owned(), name.to_owned()]))
                .is_ok_and(|found| found.is_some());
            if in_file {
                out.push(format!(
                    "{name} stands in this file. Claude Code would use it instead of your key here. Remove it."
                ));
            } else if vars.get(name).is_some() {
                out.push(format!(
                    "{name} is set in your shell. Claude Code would use it instead of your key here. Unset it."
                ));
            }
        }
    }
    out
}

impl Edit {
    /// The change, for the customer to read. The key is shown only by its beginning.
    pub fn diff(&self) -> Vec<DiffLine> {
        diff(self.old.as_deref().unwrap_or_default(), &self.new, self.secret.expose())
    }

    /// Writes the change. A dated copy of the old file is made first, beside it.
    ///
    /// # Errors
    /// The file was changed after [`super::plan`], or cannot be written. It is then as it was.
    pub fn apply(mut self, clock: &dyn Clock) -> Result<Applied, SetupError> {
        let shown = self.shown.clone();
        let io = |error: std::io::Error| trouble(&shown, &error);
        let _lock = Lock::take(&self.note_path.with_extension("lock")).map_err(io)?;
        if read_text(&self.path, &self.shown)? != self.old {
            return Err(SetupError::ChangedMeanwhile(self.shown));
        }
        let rights = fs::metadata(&self.path).ok().map(|meta| meta.permissions());
        let copy = match &self.old {
            Some(old) => Some(make_copy(&self.path, old, rights.as_ref(), clock.now()).map_err(io)?),
            None => None,
        };
        if let (Some(before), Some(copy), Some(old)) = (&mut self.note.before, &copy, &self.old)
            && let Some(place) = &mut before.copy
            && place.path.as_os_str().is_empty()
        {
            *place = Copy { path: copy.clone(), sha256: sha256(old) };
        }
        // First the note, then the file: a crash between them leaves a note about a change that did not happen, which
        // taking back can tell. The other way round nobody would know what was ours.
        let earlier = fs::read(&self.note_path).ok();
        let note = serde_json::to_vec_pretty(&self.note).map_err(|e| io(e.into()))?;
        write_private(&self.note_path, &note).map_err(io)?;
        if let Err(error) = replace(&self.path, self.new.as_bytes(), rights.as_ref()) {
            let _ = match earlier {
                Some(earlier) => write_private(&self.note_path, &earlier),
                None => fs::remove_file(&self.note_path),
            };
            return Err(io(error));
        }
        Ok(Applied { path: self.path, copy })
    }
}

/// `settings.json.before-blance-20261223-140000`, never written over.
fn make_copy(path: &Path, text: &str, rights: Option<&fs::Permissions>, now: Ms) -> std::io::Result<PathBuf> {
    use std::io::Write;
    let at = Zone::jakarta().civil(now);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let name = format!(
        "{name}.before-blance-{:04}{:02}{:02}-{:02}{:02}{:02}",
        at.year, at.month, at.day, at.hour, at.minute, at.second
    );
    for turn in 0..100 {
        let more = if turn == 0 { String::new() } else { format!("-{turn}") };
        let copy = path.with_file_name(format!("{name}{more}"));
        let mut file = match private().write(true).create_new(true).open(&copy) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        if let Some(rights) = rights {
            file.set_permissions(rights.clone())?;
        }
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        if let Some(folder) = path.parent() {
            sync_folder(folder);
        }
        return Ok(copy);
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
}

/// Takes back what [`Edit::apply`] did.
///
/// # Errors
/// The tool was not set up here, or its file cannot be understood or written.
pub fn undo(tool: Tool, places: &Places) -> Result<Undone, SetupError> {
    let note_path = note_path(tool, places);
    let shown = places.short(&note_path);
    let _lock = Lock::take(&note_path.with_extension("lock")).map_err(|e| trouble(&shown, &e))?;
    let note = note_of(tool, places).ok_or(SetupError::NotSetUp(tool.name()))?;
    let shown = places.short(&note.path);
    let io = |error: std::io::Error| trouble(&shown, &error);
    let rights = fs::metadata(&note.path).ok().map(|meta| meta.permissions());
    let undone = match read_text(&note.path, &shown)? {
        // Somebody has deleted it. That took our entries too.
        None => Undone::Deleted,
        Some(now) if sha256(&now) == note.after && note.before.is_some() => {
            match note.before.as_ref().and_then(|b| b.copy.as_ref()) {
                None => {
                    fs::remove_file(&note.path).map_err(io)?;
                    Undone::Deleted
                }
                Some(copy) => match read_text(&copy.path, &shown) {
                    Ok(Some(old)) if sha256(&old) == copy.sha256 => {
                        replace(&note.path, old.as_bytes(), rights.as_ref()).map_err(io)?;
                        Undone::Exactly
                    }
                    // The copy is gone.
                    _ => only_ours(tool, &now, &note, rights.as_ref()).map_err(|e| e.or(&shown))?,
                },
            }
        }
        Some(now) => only_ours(tool, &now, &note, rights.as_ref()).map_err(|e| e.or(&shown))?,
    };
    fs::remove_file(&note_path).map_err(io)?;
    Ok(undone)
}

enum Trouble {
    Setup(SetupError),
    Files(std::io::Error),
}

impl Trouble {
    fn or(self, shown: &str) -> SetupError {
        match self {
            Self::Setup(error) => error,
            Self::Files(error) => trouble(shown, &error),
        }
    }
}

fn only_ours(tool: Tool, now: &str, note: &Note, rights: Option<&fs::Permissions>) -> Result<Undone, Trouble> {
    let (new, left) = take_out(tool, now, note).map_err(Trouble::Setup)?;
    if new != now {
        replace(&note.path, new.as_bytes(), rights).map_err(Trouble::Files)?;
    }
    Ok(Undone::OurEntries { left })
}

/// The text without our entries, and the names of those that somebody has changed since.
fn take_out(tool: Tool, text: &str, note: &Note) -> Result<(String, Vec<String>), SetupError> {
    let mut left = Vec::new();
    if let Some(block) = &note.block {
        return Ok(match yaml::remove(text, block) {
            Some(new) => (new, left),
            None => {
                left.push("models".to_owned());
                (text.to_owned(), left)
            }
        });
    }
    if tool == Tool::Codex {
        let mut all = toml::parse(text)?;
        for entry in note.entries.iter().rev() {
            match toml::get(&all, &entry.path) {
                Some(now) if now == entry.new => toml::restore(&mut all, &entry.path, entry.old.as_deref()),
                Some(_) => left.push(entry.path.join(".")),
                None => {}
            }
        }
        for made in note.made.iter().rev() {
            toml::prune(&mut all, made);
        }
        return Ok((all.to_string(), left));
    }
    let mut all = Jsonc::parse(text)?;
    for entry in note.entries.iter().rev() {
        match (all.get(&entry.path)?, &entry.old) {
            (Some(now), Some(old)) if now == entry.new => all.restore(&entry.path, old)?,
            (Some(now), None) if now == entry.new => all.remove(&entry.path)?,
            (Some(_), _) => left.push(entry.path.join(".")),
            (None, _) => {}
        }
    }
    for made in note.made.iter().rev() {
        // From the inside out, as far as nothing else was put in.
        for depth in (made.len()..=longest(note, made)).rev() {
            if let Some(path) = note.entries.iter().find(|e| e.path.starts_with(made)).and_then(|e| e.path.get(..depth))
                && all.is_empty_object(path)?
            {
                all.remove(path)?;
            }
        }
    }
    Ok((all.into_text(), left))
}

/// The depth of the innermost object above an entry that begins with this path.
fn longest(note: &Note, made: &[String]) -> usize {
    let inside = note.entries.iter().filter(|e| e.path.starts_with(made));
    inside.map(|e| e.path.len().saturating_sub(1)).max().unwrap_or(made.len()).max(made.len())
}
