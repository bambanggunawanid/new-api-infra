use std::fmt;

use blance_common::{Id, Req};
use blance_money::Micros;
use serde::{Deserialize, Serialize};

use crate::codes::{Code, Retry};

/// A failure as we tell it: a code, one or two plain sentences, and what helps to act on it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiError {
    pub code: Code,
    pub message: String,
    /// Where in the request the problem is, for example `tools[2].type`.
    pub param: Option<String>,
    pub detail: ErrorDetail,
    /// Whole seconds.
    pub retry_after: Option<u32>,
    /// Goes into `x-should-retry`. `None`: the SDK decides by the status.
    pub should_retry: Option<bool>,
}

/// Facts that a program can use without reading the sentence.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ErrorDetail {
    /// The most the request could have cost.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub needed_idr_micro: Option<Micros>,
    /// What the key or the balance still had. Only the key's own amount for ordinary keys (35-security.md 5).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left_idr_micro: Option<Micros>,
    /// The highest output limit that would have fitted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fitting_max_tokens: Option<u64>,
    /// The page where the customer can repair it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

impl ApiError {
    /// The usual sentence and the usual answer to "try again?".
    pub fn new(code: Code) -> Self {
        Self::with(code, code.info().says)
    }

    pub fn with(code: Code, message: impl Into<String>) -> Self {
        let should_retry = (code.info().retry == Retry::No).then_some(false);
        Self {
            code,
            message: message.into(),
            param: None,
            detail: ErrorDetail::default(),
            retry_after: None,
            should_retry,
        }
    }

    #[must_use]
    pub fn at(mut self, param: impl Into<String>) -> Self {
        self.param = Some(param.into());
        self
    }

    /// The client should try again after this many seconds.
    #[must_use]
    pub const fn after(mut self, seconds: u32) -> Self {
        self.retry_after = Some(seconds);
        self.should_retry = Some(true);
        self
    }

    /// The body of `/api/v1`. The model API has its own two dialects in `blance-wire`.
    pub fn body(&self, request_id: Option<Id<Req>>) -> ErrorBody {
        ErrorBody {
            error: ErrorInBody {
                code: self.code.as_str().to_owned(),
                message: self.message.clone(),
                param: self.param.clone(),
                details: self.detail.clone(),
            },
            request_id,
        }
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ApiError {}

/// `{"error":{"code":"…","message":"…"},"request_id":"…"}`
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub error: ErrorInBody,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<Id<Req>>,
}

/// The code is text here, so an older client can read a code it does not know yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorInBody {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub param: Option<String>,
    #[serde(default, skip_serializing_if = "ErrorDetail::is_empty")]
    pub details: ErrorDetail,
}

impl ErrorDetail {
    fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}
