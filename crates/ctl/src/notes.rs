//! When backups, drills and other regular work last went well. Kept in `notes.json`, because it must be known here even
//! when the server is down.

use std::collections::BTreeMap;

use blance_common::Ms;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::files::{Files, Own};
use crate::layout::Layout;
use crate::trouble::{Result, Trouble};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub at: Option<Ms>,
    pub ok_at: Option<Ms>,
    pub error: Option<String>,
    #[serde(default)]
    pub facts: Value,
}

pub type Notes = BTreeMap<String, Note>;

pub fn load(files: &dyn Files, layout: &Layout) -> Notes {
    // Losing them only makes a warning come early, so a broken file is no error.
    files
        .read(&layout.path("notes.json"))
        .ok()
        .flatten()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn write(
    files: &dyn Files,
    layout: &Layout,
    name: &str,
    now: Ms,
    error: Option<&str>,
    facts: &Value,
) -> Result<()> {
    let mut notes = load(files, layout);
    let note = notes.entry(name.to_owned()).or_default();
    note.at = Some(now);
    note.error = error.map(str::to_owned);
    if error.is_none() {
        note.ok_at = Some(now);
        note.facts = facts.clone();
    }
    let text = serde_json::to_vec_pretty(&notes).map_err(|error| Trouble::new(error.to_string()))?;
    files.write(&layout.path("notes.json"), &text, Own::PLAIN)
}
