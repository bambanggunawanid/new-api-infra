use crate::Dialect;

/// The stable name of an error of the API door. The same in every dialect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Code {
    /// Unknown or deleted key, or something that is no key.
    InvalidApiKey,
    /// The key has passed its last day.
    KeyExpired,
    /// The customer has paused the key.
    KeyPaused,
    /// The key was stopped by us.
    KeyBlocked,
    /// The account is frozen or closing.
    AccountOnHold,
    /// The cap of the key does not cover the request.
    ApiKeySpendLimitExceeded,
    /// The balance does not cover the request.
    CreditBalanceExhausted,
    /// The provider counted more input than the credit covers.
    InputLargerThanReserved,
    /// Running requests hold the credit.
    CreditReserved,
    /// Too many requests or tokens in a minute.
    RateLimited,
    /// Too many requests at the same time.
    TooManyRunning,
    /// The key may not use this model.
    ModelNotAllowed,
    /// The key may not be used from this address.
    IpNotAllowed,
    /// The provider does not serve this country.
    CountryNotSupported,
    /// No model has this name.
    ModelNotFound,
    /// No such address or object.
    NotFound,
    /// A field or value that is not offered.
    FeatureNotOffered,
    /// The body is wrong.
    InvalidRequest,
    /// The body is too large.
    RequestTooLarge,
    /// Everything is switched off.
    ServicePaused,
    /// The model is switched off.
    ModelPaused,
    /// No provider can serve the model now.
    ModelUnavailable,
    /// The provider has too much to do.
    ProviderBusy,
    /// The provider refused the request.
    ProviderRefused,
    /// The address takes another method.
    MethodNotAllowed,
    /// An address of the makers that does not exist here.
    EndpointNotOffered,
    /// The provider failed or could not be reached.
    ProviderUnreachable,
    /// The provider took too long.
    ProviderTimeout,
    /// This server has no room for the body.
    Busy,
    /// The body did not arrive in time.
    RequestTimeout,
    /// The body is packed in a way nobody here reads.
    EncodingNotSupported,
}

/// name, HTTP status, type for Anthropic, type for OpenAI
type Row = (&'static str, u16, &'static str, &'static str);

impl Code {
    /// Every code there is.
    pub const ALL: [Self; 31] = [
        Self::InvalidApiKey,
        Self::KeyExpired,
        Self::KeyPaused,
        Self::KeyBlocked,
        Self::AccountOnHold,
        Self::ApiKeySpendLimitExceeded,
        Self::CreditBalanceExhausted,
        Self::InputLargerThanReserved,
        Self::CreditReserved,
        Self::RateLimited,
        Self::TooManyRunning,
        Self::ModelNotAllowed,
        Self::IpNotAllowed,
        Self::CountryNotSupported,
        Self::ModelNotFound,
        Self::NotFound,
        Self::FeatureNotOffered,
        Self::InvalidRequest,
        Self::RequestTooLarge,
        Self::ServicePaused,
        Self::ModelPaused,
        Self::ModelUnavailable,
        Self::ProviderBusy,
        Self::ProviderRefused,
        Self::MethodNotAllowed,
        Self::EndpointNotOffered,
        Self::ProviderUnreachable,
        Self::ProviderTimeout,
        Self::Busy,
        Self::RequestTimeout,
        Self::EncodingNotSupported,
    ];

    const fn row(self) -> Row {
        const BAD: &str = "invalid_request_error";
        const QUOTA: &str = "insufficient_quota";
        const DOWN: &str = "server_error";
        match self {
            Self::InvalidApiKey => ("invalid_api_key", 401, "authentication_error", BAD),
            Self::KeyExpired => ("key_expired", 401, "authentication_error", BAD),
            Self::KeyPaused => ("key_paused", 403, "permission_error", BAD),
            Self::KeyBlocked => ("key_blocked", 403, "permission_error", BAD),
            Self::AccountOnHold => ("account_on_hold", 403, "permission_error", BAD),
            Self::ApiKeySpendLimitExceeded => ("api_key_spend_limit_exceeded", 402, "billing_error", QUOTA),
            Self::CreditBalanceExhausted => ("credit_balance_exhausted", 402, "billing_error", QUOTA),
            Self::InputLargerThanReserved => ("input_larger_than_reserved", 402, "billing_error", QUOTA),
            Self::CreditReserved => ("credit_reserved", 429, "rate_limit_error", "rate_limit_error"),
            Self::RateLimited => ("rate_limited", 429, "rate_limit_error", "rate_limit_error"),
            Self::TooManyRunning => ("too_many_running", 429, "rate_limit_error", "rate_limit_error"),
            Self::ModelNotAllowed => ("model_not_allowed", 403, "permission_error", BAD),
            Self::IpNotAllowed => ("ip_not_allowed", 403, "permission_error", BAD),
            Self::CountryNotSupported => ("country_not_supported", 403, "permission_error", BAD),
            Self::ModelNotFound => ("model_not_found", 404, "not_found_error", BAD),
            Self::NotFound => ("not_found", 404, "not_found_error", BAD),
            Self::FeatureNotOffered => ("feature_not_offered", 400, BAD, BAD),
            Self::InvalidRequest => ("invalid_request", 400, BAD, BAD),
            Self::RequestTooLarge => ("request_too_large", 413, "request_too_large", BAD),
            Self::ServicePaused => ("service_paused", 503, "api_error", DOWN),
            Self::ModelPaused => ("model_paused", 503, "api_error", DOWN),
            Self::ModelUnavailable => ("model_unavailable", 503, "overloaded_error", DOWN),
            // Anthropic's clients know 529 as "busy", OpenAI's know 503.
            Self::ProviderBusy => ("provider_busy", 503, "overloaded_error", "service_unavailable_error"),
            Self::ProviderRefused => ("provider_refused", 403, "permission_error", BAD),
            Self::MethodNotAllowed => ("method_not_allowed", 405, BAD, BAD),
            Self::EndpointNotOffered => ("endpoint_not_offered", 404, BAD, BAD),
            Self::ProviderUnreachable => ("provider_unreachable", 503, "api_error", DOWN),
            Self::ProviderTimeout => ("provider_timeout", 503, "timeout_error", DOWN),
            Self::Busy => ("busy", 503, "overloaded_error", DOWN),
            Self::RequestTimeout => ("request_timeout", 408, "timeout_error", BAD),
            Self::EncodingNotSupported => ("encoding_not_supported", 415, BAD, BAD),
        }
    }

    /// The name that clients see.
    pub const fn as_str(self) -> &'static str {
        self.row().0
    }

    /// The HTTP status. Never 502, 504 or 520 to 527: the edge would replace the answer by its own page.
    pub const fn status(self, dialect: Dialect) -> u16 {
        match (self, dialect) {
            (Self::ProviderBusy, Dialect::Messages) => 529,
            _ => self.row().1,
        }
    }

    /// The `type` of the error in this dialect.
    pub const fn kind(self, dialect: Dialect) -> &'static str {
        match dialect {
            Dialect::Messages => self.row().2,
            Dialect::Chat | Dialect::Responses => self.row().3,
        }
    }

    /// Sending the same request again cannot help.
    pub(super) const fn is_final(self) -> bool {
        matches!(self.row().1, 400..=405 | 413 | 415) || matches!(self, Self::ServicePaused | Self::ModelPaused)
    }

    pub(super) const fn wants_retry(self) -> bool {
        matches!(self, Self::RequestTimeout | Self::CreditReserved)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn names_are_unique_and_statuses_pass_the_edge() {
        let names: HashSet<_> = Code::ALL.iter().map(|c| c.as_str()).collect();
        assert_eq!(names.len(), Code::ALL.len());
        for code in Code::ALL {
            for dialect in [Dialect::Messages, Dialect::Chat, Dialect::Responses] {
                let status = code.status(dialect);
                assert!((400..600).contains(&status) && !matches!(status, 502 | 504 | 520..=527), "{code:?}");
                assert!(!code.kind(dialect).is_empty());
            }
        }
        assert_eq!(Code::ProviderBusy.status(Dialect::Messages), 529);
        assert_eq!(Code::ProviderBusy.status(Dialect::Chat), 503);
    }
}
