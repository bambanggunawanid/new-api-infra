//! Requests of real programs, recorded against a dummy server: Claude Code 2.1.357 in auto mode and Codex 0.180.0.
//! They must reach a provider unchanged except for the splices the relay is allowed to make.

use serde_json::Value;

/// Claude Code, `POST /v1/messages?beta=true`, with `safeguards` and twelve tools.
pub const CLAUDE_CODE: &str = include_str!("../fixtures/claude-code-2.1.357-auto-mode.json");
/// Codex with a model whose tools stand in `tools`, among them `namespace`.
pub const CODEX_TOOLS: &str = include_str!("../fixtures/codex-0.180.0-gpt-5.4-mini.json");
/// Codex with a model whose tools stand in an input item `additional_tools`.
pub const CODEX_ADDITIONAL_TOOLS: &str = include_str!("../fixtures/codex-0.180.0-gpt-6.1-sol.json");

/// A recorded request.
#[derive(Clone, Debug)]
pub struct Recorded {
    /// With the query.
    pub path: String,
    /// All headers. The key is cut off, and the length is that of the packed body of the recording.
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: Value,
}

impl Recorded {
    /// Reads one of the constants of this module.
    pub fn read(text: &str) -> Self {
        let recorded: Value = serde_json::from_str(text).expect("the recording is JSON");
        let header = |(name, value): (&String, &Value)| (name.clone(), value.as_str().unwrap_or_default().to_owned());
        Self {
            path: recorded["path"].as_str().unwrap_or_default().to_owned(),
            headers: recorded["headers"].as_object().into_iter().flatten().map(header).collect(),
            body: recorded["body"].clone(),
        }
    }

    /// The headers that say what is asked for, without those of the connection and the login.
    pub fn own_headers(&self) -> Vec<(String, String)> {
        const NOT: [&str; 5] = ["authorization", "connection", "host", "accept-encoding", "content-length"];
        self.headers.iter().filter(|(name, _)| !NOT.contains(&name.as_str())).cloned().collect()
    }
}
