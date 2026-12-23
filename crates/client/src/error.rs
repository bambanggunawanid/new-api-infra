use std::fmt;

use blance_common::{Id, Req};
use blance_shapes::codes::Retry;
use blance_shapes::{Code, ErrorDetail};

/// What went wrong between this program and the server. Its text is one or two plain sentences for a person;
/// [`Error::hint`] says what to do next.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The request did not leave this computer.
    #[error("{0} cannot be reached.")]
    Unreachable(String),
    #[error("{0} did not answer in time.")]
    Timeout(String),
    /// The connection ended early. The request may have arrived.
    #[error("The connection to {0} broke.")]
    Broken(String),
    /// The server answered with an error.
    #[error("{}", .0.message)]
    Refused(Box<Refused>),
    /// Not from our server, or from a much newer one.
    #[error("The answer of {host} could not be understood: {what}.")]
    Unexpected { host: String, what: &'static str },
    #[error("{0} sent more than this program accepts.")]
    TooLarge(String),
    /// Redirects are never followed, because a sign-in must not travel to another address.
    #[error("{from} sends on to {to}. The request was not sent there.")]
    Moved { from: String, to: String },
    /// `blance.json` names an address that does not belong to the site (35-security.md 12).
    #[error("{site} names {api} for model requests, which does not belong to it. Nothing was sent there.")]
    ForeignApi { site: String, api: String },
    /// The site names another address than at sign-in.
    #[error("{0} now uses another address for model requests than when you signed in.")]
    ApiMoved(String),
    #[error("This version is too old for the server. It needs {minimum} or newer.")]
    TooOld { minimum: String },
    #[error("You are not signed in.")]
    NotSignedIn,
    /// The wish itself is wrong, before anything was sent.
    #[error("{0}")]
    Wrong(String),
    /// This computer lacks something, for example root certificates.
    #[error("The connection could not be prepared: {0}.")]
    Local(String),
}

/// The large classes of failures. The command line turns them into exit codes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Failed,
    Usage,
    /// The balance or a cap does not allow it.
    Money,
    SignIn,
    /// The network, our server or the model's maker.
    Network,
}

impl Kind {
    /// The exit code of the command line.
    pub const fn exit_code(self) -> u8 {
        match self {
            Self::Failed => 1,
            Self::Usage => 2,
            Self::Money => 3,
            Self::SignIn => 4,
            Self::Network => 5,
        }
    }
}

/// An error answer of our server, free of anything that could steer a terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    pub status: u16,
    /// The code as it was sent. A newer server may know codes that this program does not.
    pub code: String,
    pub message: String,
    pub param: Option<String>,
    /// Amounts, and the page that repairs it. The page is kept only when it is on the site itself.
    pub detail: ErrorDetail,
    /// Seconds.
    pub retry_after: Option<u64>,
    pub should_retry: Option<bool>,
    pub request_id: Option<Id<Req>>,
}

impl Refused {
    /// The code, if this program knows it.
    pub fn known(&self) -> Option<Code> {
        Code::parse(&self.code)
    }

    /// Whether the same request can succeed later without anybody changing something.
    pub fn can_retry(&self) -> bool {
        self.should_retry.unwrap_or_else(|| match self.known() {
            Some(code) => code.info().retry == Retry::Later,
            None => matches!(self.status, 408 | 429 | 500..=599),
        })
    }

    /// The server certainly did nothing: the request was refused before it began, or it failed and cost nothing.
    ///
    /// A page of a proxy in front of our server proves nothing: the request may have been passed on before the proxy gave
    /// up. Our server never sends 502, 504 or 520 to 527 (20-relay 5.8), and its other errors carry a code or a number.
    pub(crate) fn nothing_was_done(&self) -> bool {
        let of_a_proxy = matches!(self.status, 502 | 504 | 520..=527);
        let ours = self.known().is_some() || self.request_id.is_some() || self.should_retry.is_some();
        self.status < 500 || (ours && !of_a_proxy)
    }

    pub(crate) fn kind(&self) -> Kind {
        match (self.known(), self.status) {
            (Some(Code::KeyCap | Code::BalanceExhausted | Code::InputLarger | Code::CreditReserved), _) => Kind::Money,
            (Some(Code::TokenInvalid | Code::InvalidApiKey | Code::KeyExpired), _) => Kind::SignIn,
            (_, 402) => Kind::Money,
            (_, 401) => Kind::SignIn,
            (_, 408 | 429 | 500..=599) => Kind::Network,
            _ => Kind::Failed,
        }
    }
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl Error {
    pub fn kind(&self) -> Kind {
        match self {
            Self::Unreachable(_) | Self::Timeout(_) | Self::Broken(_) => Kind::Network,
            Self::Refused(refused) => refused.kind(),
            Self::NotSignedIn | Self::ApiMoved(_) => Kind::SignIn,
            Self::Wrong(_) => Kind::Usage,
            Self::Unexpected { .. }
            | Self::TooLarge(_)
            | Self::Moved { .. }
            | Self::ForeignApi { .. }
            | Self::TooOld { .. }
            | Self::Local(_) => Kind::Failed,
        }
    }

    /// A stable name for programs that read our output.
    pub fn code(&self) -> &str {
        match self {
            Self::Unreachable(_) => "unreachable",
            Self::Timeout(_) => "timeout",
            Self::Broken(_) => "connection_broken",
            Self::Refused(refused) => &refused.code,
            Self::Unexpected { .. } => "unexpected_answer",
            Self::TooLarge(_) => "answer_too_large",
            Self::Moved { .. } => "redirect_refused",
            Self::ForeignApi { .. } => "foreign_api_address",
            Self::ApiMoved(_) => "api_address_changed",
            Self::TooOld { .. } => "update_needed",
            Self::NotSignedIn => "not_signed_in",
            Self::Wrong(_) => "invalid_request",
            Self::Local(_) => "local_problem",
        }
    }

    /// What helps, as one sentence.
    pub fn hint(&self) -> Option<String> {
        let text = match self {
            Self::Unreachable(_) | Self::Timeout(_) => "Check the network and the address, then try again.",
            Self::Broken(_) => "Try again. If it happens often, the connection is slow.",
            Self::Refused(refused) => {
                if let (Some(Code::ConfirmInBrowser), Some(url)) = (refused.known(), &refused.detail.url) {
                    return Some(format!("Confirm it here: {url}"));
                }
                return refused.known().map(|code| code.info().fix.to_owned());
            }
            Self::Unexpected { .. } | Self::TooLarge(_) => {
                "Check the address of the site. A network that asks for a sign-in of its own can also cause this."
            }
            Self::Moved { to, .. } => return Some(format!("If {to} is right, use that address.")),
            Self::ForeignApi { .. } => "Check the address of the site.",
            Self::ApiMoved(_) => "Sign in again with `blance login`.",
            Self::NotSignedIn => "Run: blance login",
            Self::TooOld { .. } => "Run: blance update",
            Self::Wrong(_) | Self::Local(_) => return None,
        };
        Some(text.to_owned())
    }

    /// The number to give to support.
    pub fn request_id(&self) -> Option<Id<Req>> {
        match self {
            Self::Refused(refused) => refused.request_id,
            _ => None,
        }
    }

    /// The answer of our server, if there was one.
    pub fn refused(&self) -> Option<&Refused> {
        match self {
            Self::Refused(refused) => Some(refused),
            _ => None,
        }
    }

    /// The server answered with this code.
    pub fn is(&self, code: Code) -> bool {
        self.refused().is_some_and(|r| r.known() == Some(code))
    }

    /// The sign-in was ended on the server.
    pub fn signed_out(&self) -> bool {
        self.is(Code::TokenInvalid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(status: u16, code: &str) -> Refused {
        Refused {
            status,
            code: code.to_owned(),
            message: "No.".to_owned(),
            param: None,
            detail: ErrorDetail::default(),
            retry_after: None,
            should_retry: None,
            request_id: None,
        }
    }

    #[test]
    fn every_error_is_a_plain_sentence_with_a_code() {
        let host = || "example.com".to_owned();
        let all = [
            (Error::Unreachable(host()), Kind::Network, true),
            (Error::Timeout(host()), Kind::Network, true),
            (Error::Broken(host()), Kind::Network, true),
            (Error::Refused(Box::new(refused(429, "rate_limited"))), Kind::Network, true),
            (Error::Unexpected { host: host(), what: "it is not JSON" }, Kind::Failed, true),
            (Error::TooLarge(host()), Kind::Failed, true),
            (Error::Moved { from: host(), to: "https://www.example.com".to_owned() }, Kind::Failed, true),
            (Error::ForeignApi { site: host(), api: "evil.net".to_owned() }, Kind::Failed, true),
            (Error::ApiMoved(host()), Kind::SignIn, true),
            (Error::TooOld { minimum: "2.0.0".to_owned() }, Kind::Failed, true),
            (Error::NotSignedIn, Kind::SignIn, true),
            (Error::Wrong("Choose a model.".to_owned()), Kind::Usage, false),
            (Error::Local("no certificates".to_owned()), Kind::Failed, false),
        ];
        let mut codes = std::collections::HashSet::new();
        for (error, kind, has_hint) in all {
            let text = error.to_string();
            assert!(text.ends_with('.') && !text.contains('!'), "{text}");
            assert_eq!((error.kind(), error.hint().is_some()), (kind, has_hint), "{text}");
            assert!(error.code().bytes().all(|b| b.is_ascii_lowercase() || b == b'_'), "{text}");
            assert!(codes.insert(error.code().to_owned()), "{text}");
        }
    }

    #[test]
    fn a_code_of_a_newer_server_is_judged_by_its_status() {
        for (status, kind, again) in [
            (400, Kind::Failed, false),
            (401, Kind::SignIn, false),
            (402, Kind::Money, false),
            (429, Kind::Network, true),
            (503, Kind::Network, true),
        ] {
            let refused = refused(status, "something_new");
            assert_eq!((refused.kind(), refused.can_retry(), refused.known()), (kind, again, None), "{status}");
        }
        assert_eq!(refused(429, "credit_reserved").kind(), Kind::Money);
        for (status, code, sure) in [
            (429, "http_429", true),
            (503, "busy", true),
            (503, "http_503", false),
            (500, "http_500", false),
            (502, "busy", false),
            (524, "http_524", false),
        ] {
            assert_eq!(refused(status, code).nothing_was_done(), sure, "{status} {code}");
        }
        assert!(Refused { should_retry: Some(true), ..refused(503, "http_503") }.nothing_was_done());
        assert!(!refused(503, "service_paused").can_retry(), "a pause without an end is not waited out");
        let told = Refused { should_retry: Some(true), ..refused(400, "something_new") };
        assert!(told.can_retry());
        let codes: Vec<u8> =
            [Kind::Failed, Kind::Usage, Kind::Money, Kind::SignIn, Kind::Network].map(Kind::exit_code).to_vec();
        assert_eq!(codes, [1, 2, 3, 4, 5]);
    }
}
