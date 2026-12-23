//! The one list of error codes. The relay, the account API, the command line and the documentation page "Errors" all
//! read this table, so a code means the same everywhere.

use std::fmt;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Whether trying the same request again can help.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Retry {
    /// It will fail again until somebody changes something.
    No,
    /// After the time in `retry-after`.
    Later,
}

/// Which door gives this code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Door {
    /// `/v1/…`
    Models,
    /// `/api/v1/…`
    Account,
    Both,
}

/// What everybody needs to know about a code.
#[derive(Clone, Copy, Debug)]
pub struct Info {
    pub code: &'static str,
    /// HTTP status. Never 502, 504 or 52x: Cloudflare would replace the answer by its own page.
    pub http: u16,
    /// `error.type` in Anthropic's format.
    pub anthropic: &'static str,
    /// `error.type` in OpenAI's format.
    pub openai: &'static str,
    pub retry: Retry,
    pub door: Door,
    /// The sentence when nothing more exact is known.
    pub says: &'static str,
    /// What to do, for the documentation.
    pub fix: &'static str,
}

macro_rules! codes {
    ($($name:ident = $code:literal, $http:literal, $anthropic:literal, $openai:literal, $retry:ident, $door:ident, $says:literal, $fix:literal;)*) => {
        /// A stable name for one kind of failure.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum Code { $($name),* }

        /// Every code, in the order of the documentation.
        pub const ALL: &[Code] = &[$(Code::$name),*];

        impl Code {
            pub const fn info(self) -> &'static Info {
                match self {
                    $(Self::$name => &Info {
                        code: $code, http: $http, anthropic: $anthropic, openai: $openai,
                        retry: Retry::$retry, door: Door::$door, says: $says, fix: $fix,
                    }),*
                }
            }
        }
    };
}

codes! {
    InvalidApiKey = "invalid_api_key", 401, "authentication_error", "invalid_request_error", No, Models,
        "This API key is not valid.",
        "Check that the whole key was copied. A deleted key never works again: create a new one.";
    KeyExpired = "key_expired", 401, "authentication_error", "invalid_request_error", No, Models,
        "This key has expired.",
        "Remove or move the end date of the key, or create a new key.";
    KeyPaused = "key_paused", 403, "permission_error", "invalid_request_error", No, Models,
        "This key is paused.",
        "Resume the key on its page.";
    KeyBlocked = "key_blocked", 403, "permission_error", "invalid_request_error", No, Models,
        "This key was stopped by our team. Contact support.",
        "Contact support. The key may have appeared in public.";
    AccountOnHold = "account_on_hold", 403, "permission_error", "invalid_request_error", No, Both,
        "This account is on hold. Contact support.",
        "Contact support.";
    KeyCap = "api_key_spend_limit_exceeded", 402, "billing_error", "insufficient_quota", No, Models,
        "This key has reached its cap.",
        "Raise the cap of the key, or wait until its period starts again.";
    BalanceExhausted = "credit_balance_exhausted", 402, "billing_error", "insufficient_quota", No, Models,
        "This account does not have enough credit for this request.",
        "Add credit, or ask for a shorter answer with a lower output limit.";
    InputLarger = "input_larger_than_reserved", 402, "billing_error", "insufficient_quota", No, Models,
        "The model counted more input than the credit covers. Nothing was charged.",
        "Add credit or raise the cap, then send the request again.";
    CreditReserved = "credit_reserved", 429, "rate_limit_error", "rate_limit_error", Later, Models,
        "Other running requests hold the credit this request needs. Try again when they are done.",
        "Wait for the time in retry-after, run fewer requests at once, or add credit.";
    RateLimited = "rate_limited", 429, "rate_limit_error", "rate_limit_error", Later, Both,
        "Too many requests in a short time.",
        "Wait for the time in retry-after.";
    TooManyRunning = "too_many_running", 429, "rate_limit_error", "rate_limit_error", Later, Models,
        "Too many requests are running at once.",
        "Wait until some of them are done.";
    ModelNotAllowed = "model_not_allowed", 403, "permission_error", "invalid_request_error", No, Models,
        "This key may not use this model.",
        "Add the model to the key's list of models.";
    IpNotAllowed = "ip_not_allowed", 403, "permission_error", "invalid_request_error", No, Models,
        "This key does not accept requests from this address.",
        "Add the address to the key's list of addresses.";
    CountryNotSupported = "country_not_supported", 403, "permission_error", "invalid_request_error", No, Models,
        "This model is not available in your country.",
        "Use a model of another maker. The list of models shows what is available to you.";
    ProviderRefused = "provider_refused", 403, "permission_error", "invalid_request_error", No, Models,
        "The model's maker refused this request.",
        "Change the content of the request. Nothing was charged.";
    ModelNotFound = "model_not_found", 404, "not_found_error", "invalid_request_error", No, Models,
        "This model does not exist here.",
        "Use an id from the list of models.";
    NotFound = "not_found", 404, "not_found_error", "invalid_request_error", No, Both,
        "There is nothing at this address.",
        "Check the address and the id.";
    EndpointNotOffered = "endpoint_not_offered", 404, "not_found_error", "invalid_request_error", No, Models,
        "This endpoint is not offered here.",
        "The documentation lists the endpoints.";
    MethodNotAllowed = "method_not_allowed", 405, "invalid_request_error", "invalid_request_error", No, Both,
        "This address does not accept this method.",
        "Use the method from the documentation, usually POST.";
    FeatureNotOffered = "feature_not_offered", 400, "invalid_request_error", "invalid_request_error", No, Models,
        "This request uses something that is not offered here.",
        "Remove the part that the message names.";
    InvalidRequest = "invalid_request", 400, "invalid_request_error", "invalid_request_error", No, Both,
        "The request is not in the expected form.",
        "Correct the part that the message names.";
    RequestTooLarge = "request_too_large", 413, "request_too_large", "invalid_request_error", No, Models,
        "The request is larger than 32 MB.",
        "Send less at once, for example smaller images.";
    RequestTimeout = "request_timeout", 408, "timeout_error", "invalid_request_error", Later, Models,
        "The request did not arrive completely in time.",
        "Send it again. If it happens often, the connection is slow.";
    EncodingNotSupported = "encoding_not_supported", 415, "invalid_request_error", "invalid_request_error", No, Models,
        "The body may be plain or gzip.",
        "Remove the content-encoding header or use gzip.";
    ServicePaused = "service_paused", 503, "api_error", "server_error", No, Both,
        "Requests are paused for maintenance.",
        "Look at the status page and try again later.";
    ModelPaused = "model_paused", 503, "api_error", "server_error", No, Models,
        "This model is paused at the moment.",
        "Use another model, or try again later.";
    ModelUnavailable = "model_unavailable", 503, "overloaded_error", "server_error", Later, Models,
        "This model is not answering right now. You were not charged.",
        "Try again shortly, or use another model.";
    Busy = "busy", 503, "overloaded_error", "server_error", Later, Both,
        "The service is busy. Try again in a moment.",
        "Wait for the time in retry-after.";
    ProviderBusy = "provider_busy", 503, "overloaded_error", "service_unavailable_error", Later, Models,
        "The model's maker is overloaded. You were not charged.",
        "Wait for the time in retry-after.";
    ProviderUnreachable = "provider_unreachable", 503, "api_error", "server_error", Later, Models,
        "The model's maker could not be reached. You were not charged.",
        "Try again shortly.";
    ProviderTimeout = "provider_timeout", 503, "timeout_error", "server_error", Later, Models,
        "The model did not answer in time. You were not charged.",
        "Try again, or ask for a shorter answer.";
    Internal = "internal_error", 500, "api_error", "server_error", Later, Both,
        "Something went wrong on our side. You were not charged.",
        "Try again. If it stays, send support the request id.";
    TokenInvalid = "token_invalid", 401, "authentication_error", "invalid_request_error", No, Account,
        "You are signed out.",
        "Sign in again with `blance login`, or create a new token.";
    ScopeMissing = "scope_missing", 403, "permission_error", "invalid_request_error", No, Account,
        "This token may not do that.",
        "Create a token with the scope that the message names.";
    ConfirmInBrowser = "confirm_in_browser", 403, "permission_error", "invalid_request_error", No, Account,
        "This has to be confirmed on the website.",
        "Open the address in the message and confirm there.";
    CapRequired = "cap_required", 400, "invalid_request_error", "invalid_request_error", No, Account,
        "Every key needs a cap.",
        "Send cap_idr_micro.";
    TooManyKeys = "too_many_keys", 409, "invalid_request_error", "invalid_request_error", No, Account,
        "This account has the largest number of keys.",
        "Delete keys that are not used any more.";
    VersionConflict = "version_conflict", 409, "invalid_request_error", "invalid_request_error", No, Account,
        "This key was changed in the meantime. Load it again.",
        "Read the key again and repeat the change.";
    IdempotencyConflict = "idempotency_conflict", 409, "invalid_request_error", "invalid_request_error", No, Account,
        "This Idempotency-Key was already used for another request.",
        "Use a new Idempotency-Key for every new action.";
    AlreadyCreated = "already_created", 409, "invalid_request_error", "invalid_request_error", No, Account,
        "This was already created. The key is shown only for 10 minutes.",
        "Open the key on the website to see it again.";
    TooManyAttempts = "too_many_attempts", 429, "rate_limit_error", "rate_limit_error", Later, Account,
        "Too many wrong attempts. Wait a while.",
        "Wait for the time in retry-after.";
}

impl Code {
    pub const fn as_str(self) -> &'static str {
        self.info().code
    }

    /// The status for a dialect: Anthropic has its own number for "overloaded".
    pub const fn http(self, anthropic_dialect: bool) -> u16 {
        match self {
            Self::ProviderBusy if anthropic_dialect => 529,
            _ => self.info().http,
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        ALL.iter().copied().find(|code| code.as_str() == text)
    }
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for Code {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Code {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).ok_or_else(|| D::Error::custom("not a known error code"))
    }
}
