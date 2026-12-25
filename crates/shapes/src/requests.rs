use blance_common::{Id, Key, Ms, Req};
use blance_money::Micros;
use serde::{Deserialize, Serialize};

/// Which format a request came in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Endpoint {
    Messages,
    Chat,
    Responses,
    Embeddings,
}

impl Endpoint {
    pub const ALL: [Self; 4] = [Self::Messages, Self::Chat, Self::Responses, Self::Embeddings];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Messages => "messages",
            Self::Chat => "chat",
            Self::Responses => "responses",
            Self::Embeddings => "embeddings",
        }
    }

    pub const fn path(self) -> &'static str {
        match self {
            Self::Messages => "/v1/messages",
            Self::Chat => "/v1/chat/completions",
            Self::Responses => "/v1/responses",
            Self::Embeddings => "/v1/embeddings",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.as_str() == text)
    }
}

/// How a request ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestState {
    Running,
    Ok,
    /// The provider ended early.
    Cut,
    /// The customer disconnected.
    Left,
    /// Ended by us, or because the customer asked for it.
    Stopped,
    /// An error; free.
    Failed,
    /// Our own crash; free.
    Lost,
}

impl RequestState {
    pub const ALL: [Self; 7] =
        [Self::Running, Self::Ok, Self::Cut, Self::Left, Self::Stopped, Self::Failed, Self::Lost];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Ok => "ok",
            Self::Cut => "cut",
            Self::Left => "left",
            Self::Stopped => "stopped",
            Self::Failed => "failed",
            Self::Lost => "lost",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.as_str() == text)
    }
}

/// One model request, as lists show it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestRow {
    pub id: Id<Req>,
    pub at: Ms,
    pub key_id: Id<Key>,
    pub key_name: String,
    pub model: String,
    pub endpoint: Endpoint,
    pub streamed: bool,
    pub state: RequestState,
    pub http_status: Option<u16>,
    pub error_code: Option<String>,
    /// All input, cache included.
    pub input_tokens: u64,
    /// The part of it that was read from the prompt cache.
    pub cached_tokens: u64,
    /// All output, thinking included.
    pub output_tokens: u64,
    /// While it runs: held. Afterwards: what it cost.
    pub cost_idr_micro: Micros,
    pub held_idr_micro: Micros,
    pub first_token_ms: Option<i64>,
    pub total_ms: Option<i64>,
    /// The numbers were counted by us, because the model's maker did not report them.
    pub estimated: bool,
}

/// What a line of a receipt is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineKind {
    Input,
    #[serde(rename = "cache_write_5m")]
    CacheWrite5m,
    #[serde(rename = "cache_write_1h")]
    CacheWrite1h,
    CacheRead,
    Output,
    /// A fixed price per request.
    Request,
    /// What parts that the provider prices one by one cost beyond the lines above. No tokens and no rate.
    Parts,
    /// Below zero: used, but not charged, because key and balance did not have that much left. No tokens and no rate.
    NotCharged,
}

/// `tokens × rate = cost`. All lines of a receipt together are what was charged.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    pub kind: LineKind,
    pub tokens: u64,
    pub rate_idr_per_mtok: i64,
    pub cost_idr_micro: Micros,
}

/// One request with its arithmetic. `GET /api/v1/requests/{id}`
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub request: RequestRow,
    pub lines: Vec<Line>,
    /// The long-prompt prices were used.
    pub long_price: bool,
    /// Part of the output.
    pub thinking_tokens: u64,
    pub held_first_idr_micro: Micros,
    pub held_last_idr_micro: Micros,
    /// Everything that was held and not used, whether it came back at the first token or at the end: the larger hold less the
    /// cost. Nothing while it runs.
    pub returned_idr_micro: Micros,
    pub limit_asked: Option<u64>,
    pub limit_sent: Option<u64>,
    pub stop_reason: Option<String>,
}

/// The event `blance_receipt` at the end of a stream, only for clients that send `x-blance-receipt: 1`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamReceipt {
    #[serde(rename = "type")]
    pub kind: String,
    pub request_id: Id<Req>,
    pub cost_idr_micro: Micros,
    /// `None` for ordinary keys: whoever holds a key must not learn the balance.
    pub balance_idr_micro: Option<Micros>,
    pub key_left_idr_micro: Micros,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

impl StreamReceipt {
    pub const EVENT: &'static str = "blance_receipt";
}
