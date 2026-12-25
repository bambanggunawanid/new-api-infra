use blance_common::{Country, Dev, Id, Key, Ms, Usr};
use blance_money::Micros;
use serde::{Deserialize, Serialize};

use crate::{Endpoint, Scope};

/// A part of a list. `next_cursor` goes into `?cursor=` for the next part.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Page<T> {
    pub data: Vec<T>,
    pub next_cursor: Option<String>,
}

impl<T> Page<T> {
    /// A list that is complete.
    pub const fn whole(data: Vec<T>) -> Self {
        Self { data, next_cursor: None }
    }
}

/// `GET /api/v1/me`
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Me {
    pub id: Id<Usr>,
    pub username: String,
    pub display_name: String,
    /// `None` for an account that has not given an address yet.
    pub email: Option<String>,
    pub time_zone: String,
    /// `en` or `id`
    pub language: String,
    pub country: Option<Country>,
    pub scopes: Vec<Scope>,
    /// The device this token belongs to; `None` for a personal token.
    pub device: Option<DeviceRef>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceRef {
    pub id: Id<Dev>,
    pub name: String,
    /// The key this device spends with.
    pub key_id: Option<Id<Key>>,
}

/// `GET /api/v1/balance`
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Balance {
    pub balance_idr_micro: Micros,
    /// Set aside for running requests.
    pub held_idr_micro: Micros,
    /// Balance less held: what a new request can use.
    pub free_idr_micro: Micros,
    pub running_requests: u32,
}

/// A model as a customer can buy it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelCard {
    pub id: String,
    pub name: String,
    pub maker: String,
    pub description: String,
    pub context_tokens: u64,
    pub max_output_tokens: u64,
    /// `text`, `image`, `pdf`
    pub input: Vec<String>,
    /// `tools`, `json`, `thinking` …
    pub features: Vec<String>,
    pub endpoints: Vec<Endpoint>,
    pub price: Price,
    /// Set when the maker will switch the model off.
    pub retires_at: Option<Ms>,
    /// `false` while the model is paused or its maker does not answer.
    pub available: bool,
}

/// Whole rupiah per 1 000 000 tokens, or micro-rupiah per request.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Price {
    pub input_idr_per_mtok: i64,
    pub output_idr_per_mtok: i64,
    pub cache_write_5m_idr_per_mtok: i64,
    pub cache_write_1h_idr_per_mtok: i64,
    pub cache_read_idr_per_mtok: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub per_request_idr_micro: Option<Micros>,
    /// Above this much input the `long_` prices count for the whole request.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub long_over_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub long_input_idr_per_mtok: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub long_output_idr_per_mtok: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub long_cache_write_5m_idr_per_mtok: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub long_cache_write_1h_idr_per_mtok: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub long_cache_read_idr_per_mtok: Option<i64>,
}

/// Sums over many requests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub requests: u64,
    pub failed: u64,
    pub input_tokens: u64,
    pub cached_tokens: u64,
    pub output_tokens: u64,
    pub cost_idr_micro: Micros,
}

/// `GET /api/v1/usage?from=&to=&group_by=day|model|key`
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageReport {
    pub from: Ms,
    pub to: Ms,
    pub time_zone: String,
    pub total: Usage,
    pub groups: Vec<UsageGroup>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageGroup {
    /// A date such as `2026-12-23`, a model id or a key id.
    pub id: String,
    pub name: String,
    #[serde(flatten)]
    pub usage: Usage,
}
