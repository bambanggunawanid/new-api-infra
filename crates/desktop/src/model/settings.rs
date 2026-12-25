use std::collections::BTreeSet;
use std::path::PathBuf;

use blance_common::{Id, Key};
use blance_tiles::Lang;
use serde::{Deserialize, Serialize};

/// The text sizes a customer can choose, in percent.
pub const TEXT_SIZES: [u16; 7] = [85, 92, 100, 110, 120, 135, 150];

/// Light, dark, or what the computer says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Looks {
    #[default]
    System,
    Light,
    Dark,
}

/// Everything the customer can set. Stored as `desktop.toml`; what is missing there has the value of [`Default`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub language: Lang,
    pub looks: Looks,
    /// Percent, one of [`TEXT_SIZES`].
    pub text_size: u16,
    /// Enter sends and Shift+Enter makes a new line; or the other way round.
    pub enter_sends: bool,
    pub start_at_login: bool,
    /// Off until the customer switches it on.
    pub quick_shortcut: bool,
    pub notices: bool,
    pub model: Option<String>,
    pub hidden_models: BTreeSet<String>,
    /// The key the app spends with. `None`: the one it got at sign-in.
    pub key: Option<Id<Key>>,
    /// `None`: the usual folder.
    pub history: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: Lang::En,
            looks: Looks::System,
            text_size: 100,
            enter_sends: true,
            start_at_login: false,
            quick_shortcut: false,
            notices: true,
            model: None,
            hidden_models: BTreeSet::new(),
            key: None,
            history: None,
        }
    }
}

impl Settings {
    /// The next larger (`1`) or smaller (`-1`) text; `0` is the normal size.
    pub fn step_text(&mut self, step: i8) {
        let at = TEXT_SIZES.iter().position(|s| *s >= self.text_size).unwrap_or(TEXT_SIZES.len() - 1);
        let at = match step {
            0 => 2,
            1.. => (at + 1).min(TEXT_SIZES.len() - 1),
            _ => at.saturating_sub(1),
        };
        self.text_size = TEXT_SIZES.get(at).copied().unwrap_or(100);
    }
}
