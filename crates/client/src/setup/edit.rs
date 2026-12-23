use std::fs;
use std::path::{Path, PathBuf};

use blance_common::{Clock, Ms, Secret, Zone};

use super::diff::{DiffLine, diff};
use super::files::settings_file;
use super::jsonc::Jsonc;
use super::note::{self, Copy, Entry, LARGEST, Note, sha256};
use super::tools::Change;
use super::{Facts, Plan, SetupError, Tool, toml, yaml};
use crate::files::{
    Lock, behind_links, mode_of, private, read_at_most, replace, sync_folder, with_mode, write_private,
};
use crate::places::{Places, System, Vars};

/// The rights of everybody but the owner.
const OTHERS: u32 = 0o077;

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

/// A file whose change was taken back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TakenBack {
    pub path: PathBuf,
    /// For sentences: `~/.claude/settings.json`.
    pub shown: String,
    pub how: Undone,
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

fn lock_path(tool: Tool, places: &Places) -> PathBuf {
    note::folder(places).join(format!("{}.lock", tool.id()))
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
    let path = behind_links(&path);
    let shown = places.short(&path);
    let old = read_text(&path, &shown)?;
    let earlier = match (note::of(tool, &path, places), &old) {
        (Some(note), Some(old)) => Some(note.in_force(tool, old)),
        // The file is gone: this is a first time again.
        _ => None,
    };
    // An earlier change of ours is taken out first, so a second run never stacks up.
    let base = match (&earlier, &old) {
        (Some(note), Some(old)) => note.take_out(tool, old)?.0,
        _ => old.clone().unwrap_or_default(),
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
    let mut warnings = warnings(tool, &base, vars);
    if new.contains(facts.key.expose()) && others_can_read(&path) {
        warnings.push(format!(
            "Other users of this computer can read {shown} now. The key will stand in it, so it will be closed to them."
        ));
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
    })))
}

/// The text with our entries, and what has to be remembered about them.
fn changed(change: Change, base: &str) -> Result<(String, Note), SetupError> {
    let mut note = Note::default();
    let new = match change {
        Change::Json(entries) => {
            let mut all = Jsonc::parse(base)?;
            for (at, value) in entries {
                let before = all.get(&at)?;
                note.made.extend(all.set(&at, &value)?);
                let now = all.get(&at)?.unwrap_or_default();
                note.entries.push(Entry { path: at, old: before, new: now });
            }
            all.into_text()
        }
        Change::Toml(entries) => {
            let mut all = toml::parse(base)?;
            for (at, value) in &entries {
                note.entries.push(Entry { path: at.clone(), old: toml::get(&all, at), new: String::new() });
                note.made.extend(toml::set(&mut all, at, value)?);
            }
            for entry in &mut note.entries {
                entry.new = toml::get(&all, &entry.path).unwrap_or_default();
            }
            toml::text(&all, base)
        }
        Change::Yaml(fields) => {
            let (new, block) = yaml::add(base, &fields)?;
            note.block = Some(block);
            new
        }
    };
    Ok((new, note))
}

fn rights_of(path: &Path) -> Option<fs::Permissions> {
    fs::metadata(path).ok().map(|meta| meta.permissions())
}

fn others_can_read(path: &Path) -> bool {
    rights_of(path).as_ref().and_then(mode_of).is_some_and(|mode| mode & OTHERS != 0)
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
    /// The change, for the customer to read. Keys are shown only by their beginning.
    pub fn diff(&self) -> Vec<DiffLine> {
        diff(self.old.as_deref().unwrap_or_default(), &self.new)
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
        if self.new.contains(self.secret.expose())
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
fn make_copy(path: &Path, text: &str, now: Ms) -> std::io::Result<PathBuf> {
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

/// Takes back what [`Edit::apply`] did, in every settings file of the tool that was changed here.
///
/// # Errors
/// The tool was not set up here, or a file of it cannot be understood or written. The other files are done then.
pub fn undo(tool: Tool, places: &Places) -> Result<Vec<TakenBack>, SetupError> {
    let lock = lock_path(tool, places);
    let _lock = Lock::take(&lock).map_err(|e| trouble(&places.short(&lock), &e))?;
    let notes = note::all(tool, places);
    if notes.is_empty() {
        return Err(SetupError::NotSetUp(tool.name()));
    }
    let mut done = Vec::with_capacity(notes.len());
    let mut failed = None;
    for (note_path, note) in notes {
        let (path, shown) = (note.path.clone(), places.short(&note.path));
        let how = take_back(tool, note, &shown)
            .and_then(|how| fs::remove_file(&note_path).map(|()| how).map_err(|e| trouble(&shown, &e)));
        match how {
            Ok(how) => done.push(TakenBack { path, shown, how }),
            Err(error) => failed = failed.or(Some(error)),
        }
    }
    failed.map_or(Ok(done), Err)
}

fn take_back(tool: Tool, note: Note, shown: &str) -> Result<Undone, SetupError> {
    let io = |error: std::io::Error| trouble(shown, &error);
    // Somebody has deleted the file. That took our entries too.
    let Some(now) = read_text(&note.path, shown)? else { return Ok(Undone::Deleted) };
    let note = note.in_force(tool, &now);
    let rights = rights_of(&note.path);
    let write = |text: &str, give_back: bool| {
        // The rights that we took away, if they are still as we left them.
        let given = rights.as_ref().zip(note.mode).filter(|_| give_back);
        let given = given.filter(|(now, mode)| mode_of(now) == Some(mode & !OTHERS));
        let given = given.map(|(now, mode)| with_mode(now, mode));
        replace(&note.path, text.as_bytes(), given.as_ref().or(rights.as_ref())).map_err(io)
    };
    if sha256(&now) == note.after {
        match note.before.as_ref().map(Copy::text) {
            None => {
                fs::remove_file(&note.path).map_err(io)?;
                return Ok(Undone::Deleted);
            }
            Some(Some(old)) => {
                write(&old, true)?;
                return Ok(Undone::Exactly);
            }
            // The copy is gone or was changed.
            Some(None) => {}
        }
    } else if note.before.as_ref().is_some_and(|copy| copy.sha256 == sha256(&now)) {
        // Cut off before the file was written, or taken back by hand.
        return Ok(Undone::Exactly);
    }
    let (new, left) = note.take_out(tool, &now)?;
    if new != now || note.mode.is_some() {
        write(&new, left.is_empty())?;
    }
    Ok(Undone::OurEntries { left })
}
