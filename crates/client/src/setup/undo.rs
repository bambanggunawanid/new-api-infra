//! Taking a change back.

use std::fs;
use std::path::{Path, PathBuf};

use blance_common::Clock;

use super::edit::{OTHERS, lock_path, make_copy, read_text, rights_of, trouble};
use super::files::settings_file;
use super::note::{self, Copy, Note, sha256};
use super::{SetupError, Tool, ours};
use crate::files::{Lock, behind_links, mode_of, replace, with_mode};
use crate::places::{Places, System, Vars};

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
    /// There was no note of ours, but entries that are ours by their look. They are gone; the file before that is here,
    /// without the key if one stood in it.
    Recognised { copy: PathBuf },
}

/// Takes back what [`super::Edit::apply`] did, in every settings file of the tool that was changed here, and in the one
/// that is in use when it was copied from another computer. `api` is our address for model requests, if it is known.
///
/// # Errors
/// Nothing of ours is there, or a file cannot be understood or written. The other files are done then.
pub fn undo(
    tool: Tool,
    vars: &Vars,
    places: &Places,
    api: Option<&str>,
    clock: &dyn Clock,
) -> Result<Vec<TakenBack>, SetupError> {
    let lock = lock_path(tool, places);
    let _lock = Lock::take(&lock).map_err(|e| trouble(&places.short(&lock), &e))?;
    // The file in use, as long as no note of ours is about it.
    let mut unknown = settings_file(tool, vars, &places.home, System::this()).map(|path| behind_links(&path));
    let mut done = Vec::new();
    let mut failed = None;
    for (note_path, note) in note::all(tool, places) {
        let (path, shown) = (note.path.clone(), places.short(&note.path));
        unknown = unknown.filter(|other| *other != path);
        let how = take_back(tool, note, &shown)
            .and_then(|how| fs::remove_file(&note_path).map(|()| how).map_err(|e| trouble(&shown, &e)));
        match how {
            Ok(how) => done.push(TakenBack { path, shown, how }),
            Err(error) => failed = failed.or(Some(error)),
        }
    }
    if let Some(path) = unknown {
        let shown = places.short(&path);
        match by_look(tool, &path, &shown, api, clock) {
            Ok(Some(how)) => done.push(TakenBack { path, shown, how }),
            Ok(None) => {}
            // We never wrote this file, so its mistakes matter only when there is nothing else to say.
            Err(error) if done.is_empty() => failed = failed.or(Some(error)),
            Err(_) => {}
        }
    }
    match failed {
        Some(error) => Err(error),
        None if done.is_empty() => Err(SetupError::NotSetUp(tool.name())),
        None => Ok(done),
    }
}

/// Takes out what is ours by its look. `None`: there is nothing.
fn by_look(
    tool: Tool,
    path: &Path,
    shown: &str,
    api: Option<&str>,
    clock: &dyn Clock,
) -> Result<Option<Undone>, SetupError> {
    let io = |error: std::io::Error| trouble(shown, &error);
    let Some(old) = read_text(path, shown)? else { return Ok(None) };
    let Some(ours) = ours::look(tool, &old, api)? else { return Ok(None) };
    let new = ours::remove(tool, &old, &ours)?;
    // Nobody can tell whether a model was chosen before us, so the customer can look it up in the copy.
    let copy = make_copy(path, &ours::without_key(&old, &ours), clock.now()).map_err(io)?;
    replace(path, new.as_bytes(), rights_of(path).as_ref()).map_err(io)?;
    Ok(Some(Undone::Recognised { copy }))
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
