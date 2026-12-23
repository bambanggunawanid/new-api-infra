use std::path::PathBuf;

use blance_common::Secret;
use blance_shapes::{Endpoint, ModelCard};

use super::{SetupError, Tool};
use crate::Site;

/// What goes into the settings of a tool.
#[derive(Clone, Debug)]
pub struct Facts {
    /// `https://api.example.com`, without `/v1`.
    pub api: String,
    /// The name of the service.
    pub service: String,
    /// The full path of our own program.
    pub program: PathBuf,
    /// `blance` alone finds it in a new shell.
    pub program_on_path: bool,
    pub picks: Picks,
    /// The key made for this tool.
    pub key: Secret<String>,
    /// Longest answers are limited to 16.000 tokens, so that a small balance is not held by one request.
    pub small_balance: bool,
}

/// Which models a tool gets.
#[derive(Clone, Debug, Default)]
pub struct Picks {
    /// All that are offered, in the order of the price list.
    pub models: Vec<ModelCard>,
    /// What the customer asked for.
    pub wished: Option<String>,
}

impl Facts {
    pub fn new(site: &Site, program: PathBuf, picks: Picks, key: Secret<String>) -> Self {
        Self {
            api: site.api.to_string(),
            service: site.name.clone(),
            program,
            program_on_path: true,
            picks,
            key,
            small_balance: false,
        }
    }

    /// The command that prints the key of a tool.
    pub(super) fn token_command(&self, tool: Tool) -> String {
        if self.program_on_path {
            return format!("blance token {}", tool.id());
        }
        let path = self.program.display().to_string();
        let plain = path.bytes().all(|b| b.is_ascii_alphanumeric() || b"/\\._-:".contains(&b));
        let path = if plain { path } else { format!("\"{}\"", path.replace('"', "\\\"")) };
        format!("{path} token {}", tool.id())
    }
}

impl Picks {
    /// Models that answer at this endpoint, in order. A model that is away for a moment still counts.
    pub fn with(&self, endpoint: Endpoint) -> impl Iterator<Item = &ModelCard> {
        self.models.iter().filter(move |m| m.endpoints.contains(&endpoint))
    }

    /// The model for a tool with one model: the wish, if it works there, else the first that does.
    pub(super) fn one(&self, endpoint: Endpoint, tool: Tool) -> Result<&ModelCard, SetupError> {
        let mut fitting = self.with(endpoint);
        let found = match &self.wished {
            Some(wish) => fitting.find(|m| m.id == *wish),
            None => fitting.next(),
        };
        found.ok_or(SetupError::NoModel(tool.name()))
    }

    /// The first model whose id names this family.
    pub(super) fn family(&self, name: &str) -> Option<&str> {
        self.with(Endpoint::Messages).find(|m| m.id.contains("claude") && m.id.contains(name)).map(|m| m.id.as_str())
    }
}
