//! Setting up coding tools: where their settings are, what we would change, the change itself, and taking it back.
//!
//! Nothing is written before the caller has shown [`Edit::diff`]. A file that cannot be understood is never written. Taking
//! back gives the old file byte for byte when nobody has changed it since; otherwise only our own entries go.

mod diff;
mod edit;
mod facts;
mod files;
mod jsonc;
mod launch;
mod note;
mod ours;
mod shell;
mod steps;
mod toml;
mod tools;
mod undo;
mod yaml;

use std::path::PathBuf;

pub use diff::{DiffLine, Side};
pub use edit::{Applied, Edit, key_to_come};
pub use facts::{Facts, Picks};
pub use files::{Found, find, find_program};
pub use launch::{Launch, launch, program_to_start};
pub use steps::{Missing, Steps, missing};
pub use undo::{TakenBack, Undone, undo};

use crate::places::{Places, Vars};

/// The tools of the documentation page "Coding tools".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tool {
    ClaudeCode,
    Codex,
    OpenCode,
    Zed,
    Continue,
    VsCode,
    Cline,
    Aider,
    Llm,
    OpenAiSdk,
    AnthropicSdk,
}

impl Tool {
    pub const ALL: [Self; 11] = [
        Self::ClaudeCode,
        Self::Codex,
        Self::OpenCode,
        Self::Zed,
        Self::Continue,
        Self::VsCode,
        Self::Cline,
        Self::Aider,
        Self::Llm,
        Self::OpenAiSdk,
        Self::AnthropicSdk,
    ];

    /// The name on the command line, and the name of its key.
    pub const fn id(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::Codex => "codex",
            Self::OpenCode => "opencode",
            Self::Zed => "zed",
            Self::Continue => "continue",
            Self::VsCode => "vscode",
            Self::Cline => "cline",
            Self::Aider => "aider",
            Self::Llm => "llm",
            Self::OpenAiSdk => "openai",
            Self::AnthropicSdk => "anthropic",
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
            Self::OpenCode => "OpenCode",
            Self::Zed => "Zed",
            Self::Continue => "Continue",
            Self::VsCode => "VS Code",
            Self::Cline => "Cline",
            Self::Aider => "Aider",
            Self::Llm => "llm",
            Self::OpenAiSdk => "OpenAI SDK",
            Self::AnthropicSdk => "Anthropic SDK",
        }
    }

    /// Reads the name as typed. `claude` is what people call Claude Code's program.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim().to_ascii_lowercase();
        match text.as_str() {
            "claude" => Some(Self::ClaudeCode),
            "vs-code" | "code" => Some(Self::VsCode),
            _ => Self::ALL.into_iter().find(|tool| tool.id() == text),
        }
    }

    /// Whether [`plan`] can change a file of this tool.
    pub const fn has_file(self) -> bool {
        matches!(self, Self::ClaudeCode | Self::Codex | Self::OpenCode | Self::Zed | Self::Continue)
    }

    /// Whether [`launch`] can start this tool.
    pub const fn can_start(self) -> bool {
        matches!(self, Self::ClaudeCode | Self::Codex | Self::Aider)
    }
}

/// What setting up a tool means.
#[derive(Debug)]
pub enum Plan {
    /// Change this file. Show it first.
    Edit(Box<Edit>),
    /// The file already says exactly this.
    Nothing(PathBuf),
    /// The customer does it: lines for the shell, or steps inside the tool.
    Steps(Steps),
}

/// Why a tool cannot be set up. The file is then as it was.
#[derive(Debug, thiserror::Error)]
pub enum SetupError {
    #[error("The settings have a mistake in line {line}: {why}. Nothing was changed.")]
    Syntax { line: usize, why: &'static str },
    #[error("The settings have a mistake: {0}. Nothing was changed.")]
    OtherSyntax(String),
    #[error("The settings contain {0} twice. Nothing was changed.")]
    Twice(String),
    #[error("The settings have something else at \"{0}\". Nothing was changed.")]
    OtherForm(String),
    #[error("{0} is too large or not text. Nothing was changed.")]
    NotReadable(String),
    #[error("{0} was changed in the meantime. Nothing was changed. Try again.")]
    ChangedMeanwhile(String),
    #[error("{path} cannot be written: {why}.")]
    Files { path: String, why: String },
    #[error("The folder {0} has a character that a command line would read as a command. Move the program first.")]
    OddFolder(String),
    #[error("{0} has no settings from here, so there is nothing to take back.")]
    NotSetUp(&'static str),
    #[error("No model that is offered to you works with {0}.")]
    NoModel(&'static str),
    /// `blance run` has no way to give our settings to this tool.
    #[error("{0} cannot be started from here.")]
    CannotStart(&'static str),
    #[error("{0} was not found on this computer.")]
    NotInstalled(&'static str),
}

/// Works out what setting up a tool would change. Nothing is written.
///
/// # Errors
/// The settings cannot be read or understood, or no model fits.
pub fn plan(tool: Tool, facts: &Facts, vars: &Vars, places: &Places) -> Result<Plan, SetupError> {
    match tools::entries(tool, facts)? {
        Some(change) => edit::plan(tool, &change, facts, vars, places),
        None => Ok(Plan::Steps(steps::steps(tool, facts)?)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_is_found_by_its_name() {
        for tool in Tool::ALL {
            assert_eq!(Tool::parse(tool.id()), Some(tool));
        }
        assert_eq!(Tool::parse(" Claude "), Some(Tool::ClaudeCode));
        assert_eq!(Tool::parse("cursor"), None);
    }
}
