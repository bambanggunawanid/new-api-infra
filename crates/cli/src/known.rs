//! What the program remembers between two calls: models with prices, names of keys, the zone of the account. It makes
//! questions start faster and lets the shell complete names. It may be lost at any time, and holds no secret.

use std::path::PathBuf;
use std::time::Duration;

use blance_client::files::write_private;
use blance_client::places::Places;
use blance_common::{Ms, Origin};
use blance_shapes::{Key, ModelCard};
use serde::{Deserialize, Serialize};

/// After this time the models are asked for again.
const FRESH: Duration = Duration::from_secs(24 * 60 * 60);
const LARGEST: u64 = 8 * 1024 * 1024;

/// The file.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Known {
    v: u8,
    site: String,
    /// Whose names these are: the start of the sign-in. Another sign-in may be another account.
    since: Ms,
    pub zone: Option<String>,
    models_at: Ms,
    /// Prices come only with a sign-in.
    pub priced: bool,
    pub models: Vec<ModelCard>,
    pub keys: Vec<String>,
}

const VERSION: u8 = 1;

pub fn path(places: &Places) -> PathBuf {
    places.state.join("cli-known.json")
}

impl Known {
    /// What is remembered, whoever it is for: only names, for the shell.
    pub fn any(places: &Places) -> Self {
        let small = std::fs::metadata(path(places)).is_ok_and(|meta| meta.len() <= LARGEST);
        let raw = if small { std::fs::read(path(places)).unwrap_or_default() } else { Vec::new() };
        serde_json::from_slice(&raw).ok().filter(|known: &Self| known.v == VERSION).unwrap_or_default()
    }

    /// What is remembered about this sign-in at this site.
    pub fn of(places: &Places, site: &Origin, since: Ms) -> Self {
        let known = Self::any(places);
        if known.site == site.to_string() && known.since == since {
            known
        } else {
            Self { v: VERSION, site: site.to_string(), since, ..Self::default() }
        }
    }

    pub fn models_are_fresh(&self, now: Ms) -> bool {
        !self.models.is_empty() && self.models_at <= now && now.since(self.models_at) < FRESH
    }

    pub fn set_models(&mut self, models: &[ModelCard], priced: bool, now: Ms) {
        self.models = models.to_vec();
        self.models_at = now;
        self.priced = priced;
    }

    pub fn set_keys(&mut self, keys: &[Key]) {
        self.keys = keys.iter().map(|key| key.name.clone()).collect();
    }

    /// Without it the next call is only a little slower.
    pub fn save(&self, places: &Places) {
        if let Ok(raw) = serde_json::to_vec(self) {
            let _ = write_private(&path(places), &raw);
        }
    }
}

/// Forgets everything at sign-out.
pub fn forget(places: &Places) {
    let _ = std::fs::remove_file(path(places));
}
