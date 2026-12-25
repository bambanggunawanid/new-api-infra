//! Errors of the API door: one value, three dialects.

mod account;
mod clean;
mod code;
mod frames;
mod judge;

use serde_json::{Map, Value, json};

pub use account::{AccountSign, about_account, repeats};
pub use blance_shapes::Code;
pub use clean::clean_body;
pub use frames::{LastResponse, error_frames, ping_frame};
pub use judge::{Answer, Judged, StreamError, judge, judge_stream};

use crate::Dialect;

/// `retry-after` is never longer than this: some SDKs sleep as long as they are told.
pub const LONGEST_WAIT: u64 = 60;

/// An error core answers itself.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{}: {message}", code.as_str())]
pub struct ApiError {
    /// Its stable name.
    pub code: Code,
    /// One or two plain sentences for a person.
    pub message: String,
    /// The field it is about, as a path: `input[0].tools[2].type`.
    pub param: Option<String>,
    /// Seconds until trying again makes sense, when that is known.
    pub after: Option<u64>,
    /// Overrides what the code says about trying again.
    pub retry: Option<bool>,
    /// Why there was not enough money, for programs. In Anthropic's format only: OpenAI's has no place for it.
    pub amounts: Option<Box<Amounts>>,
}

/// Amounts in micro-rupiah beside the sentence that names them, with the names of the account API's errors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Amounts {
    /// `needed_idr_micro`: the most the request could have cost.
    pub needed: Option<i64>,
    /// `left_idr_micro`: what the key or the balance still had. Never the balance for an ordinary key.
    pub left: Option<i64>,
    /// `fitting_max_tokens`: the highest output limit that would have fitted.
    pub fits: Option<u64>,
}

impl ApiError {
    /// An error with a message and nothing else.
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        Self { code, message: message.into(), param: None, after: None, retry: None, amounts: None }
    }

    /// Names the field it is about.
    #[must_use]
    pub fn at(mut self, param: impl Into<String>) -> Self {
        self.param = Some(param.into()).filter(|p| !p.is_empty());
        self
    }

    /// Trying again makes sense in this many seconds.
    #[must_use]
    pub const fn after(mut self, seconds: u64) -> Self {
        self.after = Some(seconds);
        self
    }

    /// Nobody should send this again by itself.
    #[must_use]
    pub const fn never_again(mut self) -> Self {
        self.retry = Some(false);
        self
    }

    /// The HTTP status in this dialect.
    pub const fn status(&self, dialect: Dialect) -> u16 {
        code::status(self.code, dialect)
    }

    /// The JSON body in this dialect.
    pub fn body(&self, dialect: Dialect, request_id: &str) -> String {
        match dialect {
            Dialect::Messages => {
                let mut details = Map::from_iter([("error_code".to_owned(), Value::from(self.code.as_str()))]);
                if let Some(param) = &self.param {
                    details.insert("param".to_owned(), Value::from(param.as_str()));
                }
                let amounts = self.amounts.as_deref().copied().unwrap_or_default();
                let numbers = [
                    ("needed_idr_micro", amounts.needed.map(Value::from)),
                    ("left_idr_micro", amounts.left.map(Value::from)),
                    ("fitting_max_tokens", amounts.fits.map(Value::from)),
                ];
                details.extend(numbers.into_iter().filter_map(|(name, value)| Some((name.to_owned(), value?))));
                let kind = code::kind(self.code, dialect);
                json!({
                    "type": "error",
                    "error": {"type": kind, "message": self.message, "details": details},
                    "request_id": request_id,
                })
                .to_string()
            }
            Dialect::Chat | Dialect::Responses => self.openai(),
        }
    }

    fn openai(&self) -> String {
        let kind = code::kind(self.code, Dialect::Chat);
        json!({"error": {"message": self.message, "type": kind, "param": self.param, "code": self.code.as_str()}})
            .to_string()
    }

    /// The headers `retry-after` and `x-should-retry`, where they belong.
    pub fn headers(&self, dialect: Dialect) -> Vec<(&'static str, String)> {
        let soon = self.after.is_some_and(|s| s <= LONGEST_WAIT);
        let too_long = self.after.is_some_and(|s| s > LONGEST_WAIT);
        let wait = match (self.after, self.status(dialect)) {
            // Claude Code takes these two for a rotated key and would try for minutes before it shows our sentence.
            // No official SDK sleeps that long, because all read x-should-retry first.
            (_, 401 | 403) if dialect == Dialect::Messages => Some(3600),
            (after, _) => after.map(|s| s.clamp(1, LONGEST_WAIT)),
        };
        let again = match self.retry {
            _ if too_long => Some(false),
            Some(told) => Some(told),
            None if code::wants_retry(self.code) => Some(true),
            None if code::is_final(self.code) && !soon => Some(false),
            None => None,
        };
        let mut headers = Vec::with_capacity(2);
        if let Some(wait) = wait {
            headers.push(("retry-after", wait.to_string()));
        }
        if let Some(again) = again {
            headers.push(("x-should-retry", again.to_string()));
        }
        headers
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(error: &ApiError, dialect: Dialect, name: &str) -> Option<String> {
        error.headers(dialect).into_iter().find(|h| h.0 == name).map(|h| h.1)
    }

    #[test]
    fn one_error_in_every_dialect() {
        let error = ApiError::new(Code::FeatureNotOffered, "This tool is not offered here.").at("tools[1].type");
        assert_eq!(
            error.body(Dialect::Messages, "req_1"),
            r#"{"type":"error","error":{"type":"invalid_request_error","message":"This tool is not offered here.","details":{"error_code":"feature_not_offered","param":"tools[1].type"}},"request_id":"req_1"}"#
        );
        let openai = r#"{"error":{"message":"This tool is not offered here.","type":"invalid_request_error","param":"tools[1].type","code":"feature_not_offered"}}"#;
        assert_eq!(error.body(Dialect::Chat, "req_1"), openai);
        assert_eq!(error.body(Dialect::Responses, "req_1"), openai);
        assert_eq!(error.to_string(), "feature_not_offered: This tool is not offered here.");
        assert!(ApiError::new(Code::Busy, "x").body(Dialect::Chat, "").contains(r#""param":null"#));
    }

    #[test]
    fn who_should_try_again() {
        for &code in blance_shapes::codes::ALL {
            let error = ApiError::new(code, "x");
            let again = header(&error, Dialect::Chat, "x-should-retry");
            let wanted = match error.status(Dialect::Chat) {
                400 | 401 | 402 | 403 | 404 | 405 | 409 | 413 | 415 => Some("false"),
                _ if matches!(code, Code::ServicePaused | Code::ModelPaused) => Some("false"),
                _ if matches!(code, Code::RequestTimeout | Code::CreditReserved) => Some("true"),
                _ => None,
            };
            assert_eq!(again.as_deref(), wanted, "{code:?}");
        }
    }

    #[test]
    fn waits_are_short_and_honest() {
        let paused = ApiError::new(Code::ServicePaused, "x");
        assert_eq!(header(&paused.clone().after(30), Dialect::Chat, "x-should-retry"), None);
        assert_eq!(header(&paused.clone().after(30), Dialect::Chat, "retry-after").as_deref(), Some("30"));
        assert_eq!(header(&paused.clone().after(600), Dialect::Chat, "x-should-retry").as_deref(), Some("false"));
        assert_eq!(header(&paused.after(600), Dialect::Chat, "retry-after").as_deref(), Some("60"));
        let gone = ApiError::new(Code::ModelUnavailable, "x");
        assert_eq!(header(&gone, Dialect::Messages, "x-should-retry"), None);
        assert_eq!(header(&gone.never_again(), Dialect::Messages, "x-should-retry").as_deref(), Some("false"));
        let busy = ApiError::new(Code::Busy, "x").after(0);
        assert_eq!(header(&busy, Dialect::Chat, "retry-after").as_deref(), Some("1"));
    }

    #[test]
    fn a_refused_key_ends_claude_code_at_once() {
        for code in [Code::InvalidApiKey, Code::KeyPaused, Code::ProviderRefused] {
            let error = ApiError::new(code, "x");
            assert_eq!(header(&error, Dialect::Messages, "retry-after").as_deref(), Some("3600"));
            assert_eq!(header(&error, Dialect::Messages, "x-should-retry").as_deref(), Some("false"));
            assert_eq!(header(&error, Dialect::Chat, "retry-after"), None);
        }
    }
}
