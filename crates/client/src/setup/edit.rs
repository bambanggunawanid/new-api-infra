use std::fs;
use std::path::{Path, PathBuf};

use blance_common::{Clock, Ms, Secret, Zone};

use super::diff::{DiffLine, diff};
use super::files::settings_file;
use super::jsonc::Jsonc;
use super::note::{self, Copy, Entry, LARGEST, Note, sha256};
use super::ours::{self, Ours, first_model};
use super::tools::Change;
use super::{Facts, Plan, SetupError, Tool, toml, yaml};
use crate::files::{
    Lock, behind_links, mode_of, private, read_at_most, replace, sync_folder, with_mode, write_private,
};
use crate::places::{Places, System, Vars};

/// Stands for a key that is made only when the customer has said yes.
pub(super) const NEW_KEY: &str = "THE_NEW_KEY";

/// The rights of everybody but the owner.
pub(super) const OTHERS: u32 = 0o077;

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
    /// The old text without entries of ours, when it has to be copied first.
    to_copy: Option<String>,
    secret: Secret<String>,
    note: Note,
    note_path: PathBuf,
    lock_path: PathBuf,
    /// The key stands in the file itself.
    pub holds_key: bool,
    /// The one model that the tool gets, when it gets only one.
    pub model: Option<String>,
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
    /// The copy of the file as it was without our entries. `None`: there was no file.
    pub copy: Option<PathBuf>,
}

/// The key that [`Facts`] get before the real one exists. [`Edit::use_key`] puts the real one in its place.
pub fn key_to_come() -> Secret<String> {
    Secret::new(NEW_KEY.to_owned())
}

pub(super) fn lock_path(tool: Tool, places: &Places) -> PathBuf {
    note::folder(places).join(format!("{}.lock", tool.id()))
}

pub(super) fn plan(
    tool: Tool,
    change: &Change,
    facts: &Facts,
    vars: &Vars,
    places: &Places,
) -> Result<Plan, SetupError> {
    let path = settings_file(tool, vars, &places.home, System::this()).ok_or(SetupError::NotSetUp(tool.name()))?;
    // People keep these files in a folder of their own and link to them. The link must stay a link.
    let path = behind_links(&path);
    let shown = places.short(&path);
    let old = read_text(&path, &shown)?;
    let earlier = match (note::of(tool, &path, places), &old) {
        (Some(note), Some(old)) => Some(note.in_force(tool, old)),
        // The file is gone: this is a first time again.
        _ => None,
    };
    let model = match change {
        Change::Json(entries) | Change::Toml(entries) => first_model(entries),
        Change::Yaml(fields) => fields.iter().find(|(name, _)| *name == "model").map(|(_, id)| id.clone()),
    };
    // An earlier change of ours is taken out first, so a second run never stacks up.
    let base = match (&earlier, &old) {
        (Some(note), Some(old)) => note.take_out(tool, old)?.0,
        // Settings from another computer have entries of ours and no note.
        (None, Some(old)) => match ours::look(tool, old, Some(&facts.api))? {
            // The same entries, but in another place of the file, are as good.
            Some(Ours::Entries(_)) if changed(change, old)?.0 == *old => return Ok(Plan::Nothing(path)),
            Some(ours) => ours::remove(tool, old, &ours)?,
            None => old.clone(),
        },
        (_, None) => String::new(),
    };
    let (new, mut note) = changed(change, &base)?;
    if old.as_deref() == Some(new.as_str()) {
        return Ok(Plan::Nothing(path));
    }
    note.path = path.clone();
    note.after = sha256(&new);
    let mut to_copy = old.is_some().then(|| base.clone());
    if let (Some(earlier), Some(old)) = (earlier, &old) {
        note.mode = earlier.mode;
        // Nobody has touched the file since: what was there before the first time still counts.
        if earlier.after == sha256(old) && earlier.before.as_ref().is_none_or(|copy| copy.text().is_some()) {
            note.before = earlier.before.clone();
            to_copy = None;
        }
        note.earlier = Some(Box::new(earlier));
    }
    let holds_key = new.contains(facts.key.expose().as_str());
    let mut warnings = warnings(tool, &base, vars);
    if holds_key {
        warnings.push(about_key(tool, &path, &shown));
    }
    Ok(Plan::Edit(Box::new(Edit {
        tool,
        shown,
        warnings,
        old,
        new,
        to_copy,
        secret: facts.key.clone(),
        note,
        note_path: note::place(tool, &path, places),
        lock_path: lock_path(tool, places),
        path,
        holds_key,
        model,
    })))
}

/// The text with our entries, and what has to be remembered about them.
fn changed(change: &Change, base: &str) -> Result<(String, Note), SetupError> {
    let mut note = Note::default();
    let new = match change {
        Change::Json(entries) => {
            let mut all = Jsonc::parse(base)?;
            for (at, value) in entries {
                let before = all.get(at)?;
                note.made.extend(all.set(at, value)?);
                let now = all.get(at)?.unwrap_or_default();
                note.entries.push(Entry { path: at.clone(), old: before, new: now });
            }
            all.into_text()
        }
        Change::Toml(entries) => {
            let mut all = toml::parse(base)?;
            for (at, value) in entries {
                note.entries.push(Entry { path: at.clone(), old: toml::get(&all, at), new: String::new() });
                note.made.extend(toml::set(&mut all, at, value)?);
            }
            for entry in &mut note.entries {
                entry.new = toml::get(&all, &entry.path).unwrap_or_default();
            }
            toml::text(&all, base)
        }
        Change::Yaml(fields) => {
            let (new, block) = yaml::add(base, fields)?;
            note.block = Some(block);
            new
        }
    };
    Ok((new, note))
}

pub(super) fn rights_of(path: &Path) -> Option<fs::Permissions> {
    fs::metadata(path).ok().map(|meta| meta.permissions())
}

fn others_can_read(path: &Path) -> bool {
    rights_of(path).as_ref().and_then(mode_of).is_some_and(|mode| mode & OTHERS != 0)
}

pub(super) fn read_text(path: &Path, shown: &str) -> Result<Option<String>, SetupError> {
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

pub(super) fn trouble(shown: &str, error: &std::io::Error) -> SetupError {
    SetupError::Files { path: shown.to_owned(), why: crate::one_line(&error.to_string()) }
}

/// What the customer should know about a key that will stand in the settings.
fn about_key(tool: Tool, path: &Path, shown: &str) -> String {
    if others_can_read(path) {
        return format!(
            "Other users of this computer can read {shown} now. The key will stand in it, so it will be closed to them."
        );
    }
    let private = if cfg!(unix) { " Only you can read the file." } else { "" };
    format!("{} reads the key only from this file, so the key will stand in it.{private}", tool.name())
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
    /// The change, for the customer to read. Keys are shown only by their beginning.
    pub fn diff(&self) -> Vec<DiffLine> {
        diff(self.old.as_deref().unwrap_or_default(), &self.new)
    }

    /// Puts the key that was made for the tool in the place of [`key_to_come`].
    pub fn use_key(&mut self, key: Secret<String>) {
        if self.holds_key && self.secret.expose() == NEW_KEY {
            let written = yaml::scalar(key.expose());
            self.new = self.new.replace(NEW_KEY, &written);
            self.note.block = self.note.block.take().map(|block| block.replace(NEW_KEY, &written));
            self.note.after = sha256(&self.new);
        }
        self.secret = key;
    }

    /// Writes the change. A dated copy of the old file is made first, beside it.
    ///
    /// # Errors
    /// The file was changed after [`super::plan`], or cannot be written. It is then as it was.
    pub fn apply(mut self, clock: &dyn Clock) -> Result<Applied, SetupError> {
        let shown = self.shown.clone();
        let io = |error: std::io::Error| trouble(&shown, &error);
        let _lock = Lock::take(&self.lock_path).map_err(io)?;
        if read_text(&self.path, &self.shown)? != self.old {
            return Err(SetupError::ChangedMeanwhile(self.shown));
        }
        let mut rights = rights_of(&self.path);
        if self.holds_key
            && let Some(open) = &rights
            && let Some(mode) = mode_of(open).filter(|mode| mode & OTHERS != 0)
        {
            self.note.mode.get_or_insert(mode);
            rights = Some(with_mode(open, mode & !OTHERS));
        }
        if let Some(text) = &self.to_copy {
            let path = make_copy(&self.path, text, clock.now()).map_err(io)?;
            self.note.before = Some(Copy { path, sha256: sha256(text) });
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
        Ok(Applied { path: self.path, copy: self.note.before.map(|copy| copy.path) })
    }
}

/// `settings.json.before-blance-20261223-140000`, never written over. Settings can hold keys of others, so only the owner
/// may read it.
pub(super) fn make_copy(path: &Path, text: &str, now: Ms) -> std::io::Result<PathBuf> {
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
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        if let Some(folder) = path.parent() {
            sync_folder(folder);
        }
        return Ok(copy);
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
}
