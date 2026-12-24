use std::borrow::Cow;

use bytes::Bytes;

use super::{AccountSign, ApiError, Code, about_account, clean_body};
use crate::json::Node;

/// An answer of a provider that is not a success.
#[derive(Clone, Copy, Debug)]
pub struct Answer<'a> {
    /// The HTTP status.
    pub status: u16,
    /// The body as it came.
    pub body: &'a [u8],
    /// Seconds from the header `retry-after`.
    pub retry_after: Option<u64>,
    /// The header `x-should-retry`.
    pub should_retry: Option<bool>,
    /// The name of the model as the provider knows it.
    pub model: &'a str,
}

/// An error a provider reported inside a stream that had begun well.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StreamError {
    /// The `type` of the error.
    pub kind: String,
    /// Its `code`, or `details.error_code`.
    pub code: String,
    /// The beginning of its text.
    pub message: String,
}

/// Whose problem it is. Each case carries the answer for the customer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Judged {
    /// The request is wrong. A native request gets the provider's own status and body, without ids of the owner; a
    /// converted one, or one without `body`, gets `error`.
    Request {
        /// The provider's status.
        status: u16,
        /// The provider's body after the filter.
        body: Option<Bytes>,
        /// The provider's `x-should-retry`.
        retry: Option<bool>,
        /// Our own words for the same.
        error: ApiError,
    },
    /// The owner's account has a problem: pause the provider and tell the operator, unless the sign is only words that
    /// stand in the request too.
    Account {
        /// The answer for the customer. It says nothing about the account.
        error: ApiError,
        /// How it is known.
        sign: AccountSign,
    },
    /// The provider does not know the model: skip this route and tell the operator.
    Catalogue {
        /// The answer for the customer.
        error: ApiError,
        /// `None`: it is certain. Otherwise it may also be about something that the customer has sent, tools for a model without
        /// any or a text that is flagged: this is what the refusal means if the provider lists the model after all.
        otherwise: Option<Box<Judged>>,
    },
    /// 401, 402 or 403 for another reason: probe the key. If the probe passes, the refusal belongs to the request.
    Credential(ApiError),
    /// The provider has too much to do.
    Busy(ApiError),
    /// The provider failed.
    Failed(ApiError),
}

impl Judged {
    /// The error for a customer whose request cannot be tried anywhere else.
    pub const fn error(&self) -> &ApiError {
        match self {
            Self::Request { error, .. }
            | Self::Account { error, .. }
            | Self::Catalogue { error, .. }
            | Self::Credential(error)
            | Self::Busy(error)
            | Self::Failed(error) => error,
        }
    }
}

const NOT_AVAILABLE: &str = "This model is not available right now. Choose another model or try again later.";
const BUSY: &str = "The provider of this model is very busy. Try again in a moment.";
const FAILED: &str = "The provider of this model had a problem. Try again in a moment.";
const TOO_SLOW: &str = "The provider of this model took too long. Try again, or ask for a shorter answer.";
const REFUSED: &str = "The provider of this model refused the request. Sending it again does not help.";
const OTHER_ACCOUNT: &str = "This conversation was begun with another account. Start a new one.";

/// Decides what a provider's error is about, and what the customer is told.
pub fn judge(answer: &Answer<'_>, request_id: &str) -> Judged {
    let said = Said::read(answer.body);
    if let Some(sign) = about_account(&said.kind, &said.code, &said.message) {
        return Judged::Account { error: ApiError::new(Code::ModelUnavailable, NOT_AVAILABLE).never_again(), sign };
    }
    // Core has looked the model up before, so its absence is not the customer's mistake.
    let missing =
        |otherwise| Judged::Catalogue { error: ApiError::new(Code::ModelUnavailable, NOT_AVAILABLE), otherwise };
    match answer.status {
        _ if said.code == "model_not_found" => missing(None),
        403 | 404 if begins_with(&said.message, answer.model) => missing(None),
        // Something else that a request names can be missing too, an item for example. Makers say where it stands.
        404 if !matches!(&*said.param, "" | "model") => about_request(answer, &said, request_id),
        404 => missing(Some(Box::new(about_request(answer, &said, request_id)))),
        403 if !answer.model.is_empty() && said.message.contains(answer.model) => {
            missing(Some(Box::new(refused(&said))))
        }
        401..=403 => refused(&said),
        400 | 413 | 422 => about_request(answer, &said, request_id),
        408 | 504 => Judged::Failed(ApiError::new(Code::ProviderTimeout, TOO_SLOW)),
        429 | 503 | 529 => {
            let mut error = ApiError::new(Code::ProviderBusy, BUSY);
            error.after = answer.retry_after;
            Judged::Busy(error)
        }
        _ => Judged::Failed(ApiError::new(Code::ProviderUnreachable, FAILED)),
    }
}

fn refused(said: &Said<'_>) -> Judged {
    let other = ["another organization", "different organization", "another account", "different account"];
    let begun_elsewhere = other.iter().any(|words| said.message.contains(words));
    let text = if begun_elsewhere { OTHER_ACCOUNT } else { REFUSED };
    Judged::Credential(ApiError::new(Code::ProviderRefused, text))
}

fn about_request(answer: &Answer<'_>, said: &Said<'_>, request_id: &str) -> Judged {
    let code = if answer.status == 413 { Code::RequestTooLarge } else { Code::InvalidRequest };
    let known = matches!(&*said.kind, "invalid_request_error" | "not_found_error" | "request_too_large");
    let text = if known && !said.message.is_empty() {
        String::from_utf8_lossy(&clean_body(said.message.as_bytes(), request_id)).into_owned()
    } else {
        "The provider of this model did not accept the request.".to_owned()
    };
    // A body of an unknown kind may say anything, so only our own words leave.
    let body = known.then(|| clean_body(answer.body, request_id));
    Judged::Request { status: answer.status, body, retry: answer.should_retry, error: ApiError::new(code, text) }
}

/// The answer for the customer when the error came inside the stream.
pub fn judge_stream(error: &StreamError, request_id: &str) -> ApiError {
    if about_account(&error.kind, &error.code, &error.message).is_some() {
        return ApiError::new(Code::ModelUnavailable, NOT_AVAILABLE).never_again();
    }
    let is = |names: &[&str]| names.contains(&error.kind.as_str()) || names.contains(&error.code.as_str());
    if is(&["overloaded_error", "rate_limit_error", "server_is_overloaded", "slow_down", "rate_limit_exceeded"]) {
        ApiError::new(Code::ProviderBusy, BUSY)
    } else if is(&["timeout_error"]) {
        ApiError::new(Code::ProviderTimeout, TOO_SLOW)
    } else if is(&["invalid_request_error", "context_length_exceeded", "invalid_prompt"]) && !error.message.is_empty() {
        let text = clean_body(error.message.as_bytes(), request_id);
        ApiError::new(Code::InvalidRequest, String::from_utf8_lossy(&text))
    } else {
        ApiError::new(Code::ProviderUnreachable, FAILED)
    }
}

/// Whether a text begins with the model, as makers say that they do not have it: `model: x`, ``The model `x` does not
/// exist``. Words of a customer never stand there.
fn begins_with(message: &str, model: &str) -> bool {
    let rest = ["model: ", "The model ", "The requested model "].iter().find_map(|words| message.strip_prefix(words));
    let rest = rest.map(|rest| rest.trim_start_matches(['`', '\'', '"']));
    !model.is_empty() && rest.is_some_and(|rest| rest.starts_with(model))
}

/// What an error body says, in either family's shape.
struct Said<'a> {
    kind: Cow<'a, str>,
    code: Cow<'a, str>,
    message: Cow<'a, str>,
    /// The place in the request.
    param: Cow<'a, str>,
}

impl<'a> Said<'a> {
    fn read(body: &'a [u8]) -> Self {
        let empty = Self { kind: "".into(), code: "".into(), message: "".into(), param: "".into() };
        let Ok(body) = Node::parse(body) else { return empty };
        let Some(error) = body.get("error") else { return empty };
        if let Some(message) = error.str() {
            return Self { message, ..empty };
        }
        let mut code = error.text("code");
        if code.is_empty() {
            code = error.get("details").map(|d| d.text("error_code")).unwrap_or_default();
        }
        Self { kind: error.text("type"), code, message: error.text("message"), param: error.text("param") }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(status: u16, body: &str) -> Judged {
        let body = body.as_bytes();
        judge(
            &Answer { status, body, retry_after: Some(7), should_retry: Some(false), model: "claude-opus-5-6" },
            "req_o",
        )
    }

    fn anthropic(kind: &str, message: &str, code: &str) -> String {
        format!(
            r#"{{"type":"error","error":{{"type":"{kind}","message":"{message}","details":{{"error_code":"{code}"}}}},"request_id":"req_011CSHoEeq"}}"#
        )
    }

    #[test]
    fn the_owners_account_is_never_shown() {
        for (status, body) in [
            (400, anthropic("invalid_request_error", "You have reached your specified API usage limits. Ask", "")),
            (400, anthropic("invalid_request_error", "You have reached your specified workspace API usage limits", "")),
            (400, anthropic("invalid_request_error", "You have reached your API usage limits: your organization", "")),
            (400, anthropic("invalid_request_error", "Your credit balance is too low to access the API", "")),
            (400, anthropic("invalid_request_error", "x", "organization_on_hold")),
            (429, anthropic("rate_limit_error", "x", "enforced_spend_limit_reached")),
            (402, anthropic("billing_error", "x", "")),
            (403, anthropic("permission_error", "x", "linked_billing_required")),
            (429, r#"{"error":{"message":"x","type":"insufficient_quota","param":null,"code":"slow"}}"#.to_owned()),
            (429, r#"{"error":{"message":"x","type":"y","param":null,"code":"credit_balance_exhausted"}}"#.to_owned()),
            (429, r#"{"error":{"message":"x","type":"y","code":"project_spend_limit_exceeded"}}"#.to_owned()),
        ] {
            let judged = said(status, &body);
            let Judged::Account { error, .. } = &judged else { panic!("{body}: {judged:?}") };
            assert_eq!((error.code, error.retry), (Code::ModelUnavailable, Some(false)));
            assert_eq!(error.message, NOT_AVAILABLE);
        }
    }

    #[test]
    fn a_missing_model_is_about_the_catalogue() {
        let openai = |param: &str, code: &str| {
            format!(r#"{{"error":{{"message":"no","type":"invalid_request_error","param":{param},"code":{code}}}}}"#)
        };
        for (status, body) in [
            (404, anthropic("not_found_error", "model: claude-opus-5-6", "")),
            (404, anthropic("x", "The model `claude-opus-5-6` does not exist or you do not have access to it.", "")),
            (403, anthropic("x", "The model `claude-opus-5-6` is blocked at the organization level.", "")),
            (400, openai(r#""model""#, r#""model_not_found""#)),
            (403, openai("null", r#""model_not_found""#)),
        ] {
            let judged = said(status, &body);
            assert!(matches!(judged, Judged::Catalogue { otherwise: None, .. }), "{body}: {judged:?}");
        }
    }

    #[test]
    fn security_1_what_a_customer_can_provoke_is_not_certain_to_be_about_the_catalogue() {
        // OpenAI's words for an item that would have to be stored there. Its name is the customer's own.
        let body = r#"{"error":{"message":"Item with id 'rs_claude-opus-5-6' not found.","type":"invalid_request_error","param":"input","code":null}}"#;
        let judged = said(404, body);
        let Judged::Request { status: 404, body: Some(passed), .. } = judged else { panic!("{judged:?}") };
        assert_eq!(passed, body, "the customer reads it");
        // Some makers name the model when they refuse a text, or answer 404 when it lacks what the request needs.
        let otherwise = |status: u16, body: &str| match said(status, body) {
            Judged::Catalogue { otherwise: Some(otherwise), .. } => *otherwise,
            judged => panic!("{body}: {judged:?}"),
        };
        let flagged = anthropic("permission_error", "claude-opus-5-6 requires moderation. It was flagged", "");
        assert!(matches!(otherwise(403, &flagged), Judged::Credential(_)));
        let lacks = r#"{"error":{"message":"No endpoints found that support tool use.","code":404}}"#;
        let own = |judged: &Judged| matches!(judged, Judged::Request { body: None, .. });
        assert!(own(&otherwise(404, lacks)), "a body of an unknown kind does not pass");
        assert!(own(&otherwise(404, "<html>nginx</html>")));
    }

    #[test]
    fn a_wrong_request_keeps_its_words() {
        let body = anthropic("invalid_request_error", "prompt is too long for org-AbCdEf123456", "");
        let Judged::Request { status, body, retry, error } = said(400, &body) else { panic!() };
        assert_eq!((status, retry, error.code), (400, Some(false), Code::InvalidRequest));
        assert_eq!(error.message, "prompt is too long for [removed]");
        let wanted = anthropic("invalid_request_error", "prompt is too long for [removed]", "");
        assert_eq!(body.unwrap(), wanted.replace("req_011CSHoEeq", "req_o"));

        let Judged::Request { status, error, .. } = said(413, &anthropic("request_too_large", "Too big", "")) else {
            panic!()
        };
        assert_eq!((status, error.code), (413, Code::RequestTooLarge));

        for odd in ["<html>secret host</html>", r#"{"error":"secret host"}"#, &anthropic("odd", "secret host", "")] {
            let Judged::Request { body, error, .. } = said(400, odd) else { panic!() };
            assert!(body.is_none() && !error.message.contains("secret"), "{odd}");
        }
    }

    #[test]
    fn the_rest_gets_our_own_words() {
        let judged = said(401, &anthropic("authentication_error", "invalid x-api-key", ""));
        assert!(matches!(&judged, Judged::Credential(e) if e.code == Code::ProviderRefused && e.message == REFUSED));
        let judged = said(403, &anthropic("permission_error", "The conversation is from another organization", ""));
        assert_eq!(judged.error().message, OTHER_ACCOUNT);
        for status in [429, 503, 529] {
            let judged = said(status, &anthropic("overloaded_error", "x", ""));
            assert!(matches!(&judged, Judged::Busy(e) if e.after == Some(7) && e.code == Code::ProviderBusy));
        }
        for (status, code) in [
            (500, Code::ProviderUnreachable),
            (502, Code::ProviderUnreachable),
            (522, Code::ProviderUnreachable),
            (302, Code::ProviderUnreachable),
            (504, Code::ProviderTimeout),
            (408, Code::ProviderTimeout),
        ] {
            let judged = said(status, "secret host");
            assert!(matches!(&judged, Judged::Failed(e) if e.code == code && !e.message.contains("secret")));
        }
        assert_eq!(said(404, "").error().code, Code::ModelUnavailable);
        assert!(said(400, "").error().message.contains("did not accept"));
    }

    #[test]
    fn errors_inside_a_stream() {
        let judge = |kind: &str, code: &str, message: &str| {
            judge_stream(&StreamError { kind: kind.into(), code: code.into(), message: message.into() }, "req_o")
        };
        assert_eq!(judge("overloaded_error", "", "Overloaded").code, Code::ProviderBusy);
        assert_eq!(judge("", "server_is_overloaded", "x").code, Code::ProviderBusy);
        assert_eq!(judge("timeout_error", "", "x").code, Code::ProviderTimeout);
        assert_eq!(judge("api_error", "", "host 10.0.0.1").message, FAILED);
        assert_eq!(judge("rate_limit_error", "enforced_spend_limit_reached", "x").code, Code::ModelUnavailable);
        let wrong = judge("invalid_request_error", "", "Too long for org-ABCDEFGH1");
        assert_eq!((wrong.code, wrong.message.as_str()), (Code::InvalidRequest, "Too long for [removed]"));
    }
}
