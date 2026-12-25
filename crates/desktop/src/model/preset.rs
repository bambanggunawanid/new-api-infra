use serde::{Deserialize, Serialize};

use super::{FileRef, PresetId};

/// A saved way to ask: which model, what it is told first, how long it may answer, and files that always go along.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preset {
    pub id: PresetId,
    pub name: String,
    /// `None`: the model that is chosen anyway.
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub instructions: String,
    /// Longest answer in tokens. `None`: the model's own.
    #[serde(default)]
    pub longest: Option<u64>,
    #[serde(default)]
    pub files: Vec<FileRef>,
}
