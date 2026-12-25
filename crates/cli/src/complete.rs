//! The next word for the shell: commands and options from the tree, models and keys from what the last calls saw. No server
//! is asked, because the shell waits.

use std::ffi::OsStr;

use blance_client::config::Config;
use blance_client::history::History;
use blance_client::places::{Places, System, Vars};
use blance_client::setup::Tool;
use blance_common::SystemClock;
use clap::builder::StyledStr;
use clap_complete::CompleteEnv;
use clap_complete::engine::CompletionCandidate;

use crate::known::Known;

/// The variable with which the shell asks.
const ASKED: &str = "COMPLETE";

/// Answers when the shell asked, `true` then.
pub fn answer_the_shell() -> bool {
    if std::env::var_os(ASKED).is_none() {
        return false;
    }
    let words = std::env::args_os();
    let here = std::env::current_dir().ok();
    // A failure must not appear in the middle of what somebody types.
    let _ = CompleteEnv::with_factory(crate::command).var(ASKED).try_complete(words, here.as_deref());
    true
}

fn places() -> Option<(Places, Vars)> {
    let vars = Vars::of_this_program();
    Some((Places::find(&vars, System::this())?, vars))
}

fn known() -> Known {
    places().map(|(places, _)| Known::any(&places)).unwrap_or_default()
}

fn fitting(names: impl Iterator<Item = (String, String)>, typed: &OsStr) -> Vec<CompletionCandidate> {
    let typed = typed.to_string_lossy().to_lowercase();
    names
        .filter(|(name, _)| name.to_lowercase().starts_with(&typed))
        .map(|(name, help)| CompletionCandidate::new(name).help((!help.is_empty()).then(|| StyledStr::from(help))))
        .collect()
}

pub fn models(typed: &OsStr) -> Vec<CompletionCandidate> {
    fitting(known().models.into_iter().map(|model| (model.id, model.name)), typed)
}

pub fn keys(typed: &OsStr) -> Vec<CompletionCandidate> {
    fitting(known().keys.into_iter().map(|name| (name, String::new())), typed)
}

pub fn tools(typed: &OsStr) -> Vec<CompletionCandidate> {
    fitting(Tool::ALL.into_iter().map(|tool| (tool.id().to_owned(), tool.name().to_owned())), typed)
}

pub fn conversations(typed: &OsStr) -> Vec<CompletionCandidate> {
    let Some((places, vars)) = places() else { return Vec::new() };
    let folder = Config::open(&places, &vars).ok().and_then(|config| config.settings.history_folder);
    let heads = History::new(&places, folder.as_deref(), std::sync::Arc::new(SystemClock)).list().unwrap_or_default();
    fitting(heads.into_iter().take(50).map(|head| (head.id, head.meta.title)), typed)
}
