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

    /// Codex is made for the models of OpenAI. Another one only when the customer names it.
    pub(super) fn for_codex(&self) -> Result<&ModelCard, SetupError> {
        if self.wished.is_some() {
            return self.one(Endpoint::Responses, Tool::Codex);
        }
        let ours = |m: &&ModelCard| m.maker.eq_ignore_ascii_case("openai") || m.id.starts_with("gpt-");
        self.with(Endpoint::Responses).find(ours).ok_or(SetupError::NoModel(Tool::Codex.name()))
    }

    /// The first model whose id names this family.
    pub(super) fn family(&self, name: &str) -> Option<&str> {
        self.with(Endpoint::Messages).find(|m| m.id.contains("claude") && m.id.contains(name)).map(|m| m.id.as_str())
    }
}
