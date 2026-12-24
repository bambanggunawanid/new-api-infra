use std::path::PathBuf;

use blance_common::Secret;
use blance_shapes::{Endpoint, ModelCard};

use super::{SetupError, Tool, shell};
use crate::Site;
use crate::places::System;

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
    pub(super) fn token_command(&self, tool: Tool) -> Result<String, SetupError> {
        let program =
            if self.program_on_path { "blance".to_owned() } else { shell::program(&self.program, System::this())? };
        Ok(format!("{program} token {}", tool.id()))
    }
}

impl Picks {
    /// Models that answer at this endpoint, in order. A model that is away for a moment still counts, and one whose
    /// endpoints nobody knows, because only a key is there.
    pub fn with(&self, endpoint: Endpoint) -> impl Iterator<Item = &ModelCard> {
        self.models.iter().filter(move |m| m.endpoints.is_empty() || m.endpoints.contains(&endpoint))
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

    /// Codex is made for the models of OpenAI. Another one only when the customer names it. It gets the newest `sol`,
    /// OpenAI's model for daily work, and without one the newest of all: the price list may begin with the oldest.
    pub(super) fn for_codex(&self) -> Result<&ModelCard, SetupError> {
        if self.wished.is_some() {
            return self.one(Endpoint::Responses, Tool::Codex);
        }
        let ours = |m: &&ModelCard| m.maker.eq_ignore_ascii_case("openai") || m.id.starts_with("gpt-");
        let all: Vec<&ModelCard> = self.with(Endpoint::Responses).filter(ours).collect();
        let daily = newest(all.iter().copied().filter(|m| m.id.ends_with("-sol")), |m| &m.id);
        daily.or_else(|| newest(all, |m| &m.id)).ok_or(SetupError::NoModel(Tool::Codex.name()))
    }

    /// The newest model whose id names this family. The price list may have an older one before it.
    pub(super) fn family(&self, name: &str) -> Option<&str> {
        let ids = self.with(Endpoint::Messages).map(|m| m.id.as_str());
        newest(ids.filter(|id| id.contains("claude") && id.contains(name)), |id| id)
    }
}

/// The one with the highest version. Of two that are as new, the first in the list.
fn newest<T>(all: impl IntoIterator<Item = T>, id: impl Fn(&T) -> &str) -> Option<T> {
    all.into_iter().reduce(|best, one| if version(id(&one)) > version(id(&best)) { one } else { best })
}

/// The numbers of a model's id: the version, then the day when it has one. `claude-opus-5-6` is newer than
/// `claude-opus-4-1-20250805`.
fn version(id: &str) -> (Vec<u32>, Vec<u32>) {
    let numbers = id.split(|c: char| !c.is_ascii_digit()).filter_map(|number| number.parse::<u32>().ok());
    numbers.partition(|number| *number < 1_000)
}
