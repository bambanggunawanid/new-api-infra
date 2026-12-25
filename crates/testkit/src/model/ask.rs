use serde_json::Value;

use crate::net::Call;

/// What was called.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Endpoint {
    /// `POST /v1/messages`
    Messages,
    /// `POST /v1/messages/count_tokens`
    CountTokens,
    /// `POST /v1/chat/completions`
    Chat,
    /// `POST /v1/responses`
    Responses,
    /// `POST /v1/responses/input_tokens`
    CountInput,
    /// `POST /v1/embeddings`
    Embeddings,
    /// `GET /v1/models` and `GET /v1/models/{id}`
    Models,
    /// `HEAD` or `GET /api/hello`
    Hello,
}

impl Endpoint {
    /// Whether a model works here, so that it costs money.
    pub fn generates(&self) -> bool {
        matches!(self, Self::Messages | Self::Chat | Self::Responses | Self::Embeddings)
    }

    pub(crate) fn of(path: &str) -> Option<Self> {
        Some(match path {
            "/v1/messages" => Self::Messages,
            "/v1/messages/count_tokens" => Self::CountTokens,
            "/v1/chat/completions" => Self::Chat,
            "/v1/responses" => Self::Responses,
            "/v1/responses/input_tokens" => Self::CountInput,
            "/v1/embeddings" => Self::Embeddings,
            "/api/hello" => Self::Hello,
            _ if path == "/v1/models" || path.starts_with("/v1/models/") => Self::Models,
            _ => return None,
        })
    }
}

/// A request that passed every check, for scripts that answer according to it.
#[derive(Clone, Debug)]
pub struct Ask {
    /// What was called.
    pub endpoint: Endpoint,
    /// The model that was asked for; empty where the endpoint has none.
    pub model: String,
    /// The key that was used.
    pub key: String,
    /// Whether the answer is a stream.
    pub stream: bool,
    /// The body as JSON.
    pub body: Value,
    /// The request as it came.
    pub call: Call,
}

impl Ask {
    /// The most output tokens this request allows, when it says so.
    pub fn limit(&self) -> Option<u64> {
        let field = match self.endpoint {
            Endpoint::Messages => "max_tokens",
            Endpoint::Responses => "max_output_tokens",
            Endpoint::Chat => {
                return self.body["max_completion_tokens"].as_u64().or_else(|| self.body["max_tokens"].as_u64());
            }
            _ => return None,
        };
        self.body[field].as_u64()
    }

    /// Whether this value stands in `anthropic-beta`.
    pub fn has_beta(&self, name: &str) -> bool {
        self.call.header("anthropic-beta").is_some_and(|all| all.split(',').any(|one| one.trim() == name))
    }

    /// Whether `include` asks for this.
    pub(crate) fn includes(&self, name: &str) -> bool {
        self.body["include"].as_array().is_some_and(|all| all.iter().any(|one| one == name))
    }

    pub(crate) fn stream_option(&self, name: &str) -> Option<bool> {
        self.body["stream_options"][name].as_bool()
    }
}
