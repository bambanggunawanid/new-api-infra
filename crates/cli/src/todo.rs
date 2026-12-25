//! What helps after the server has said no. The codes have such sentences too, but those are for people who write programs
//! for the API; here somebody sits at a command line.

use blance_client::Refused;
use blance_shapes::Code;

/// Stands for the name of the key until somebody knows which one it is.
pub const KEY_NAME: &str = "NAME";

/// One or two lines, with a command where there is one. `None`: the message says all.
pub fn todo(refused: &Refused) -> Option<String> {
    let url = refused.detail.url.as_deref();
    let again = || format!("Try again {}.", after(refused.retry_after));
    Some(match refused.known()? {
        Code::BalanceExhausted | Code::InputLarger => match url {
            Some(url) => format!("Add credit: {url}"),
            None => "Add credit on the website, or ask something shorter.".to_owned(),
        },
        Code::KeyCap => {
            let raise = format!("Raise it: blance keys cap {KEY_NAME} AMOUNT");
            url.map_or_else(|| raise.clone(), |url| format!("{raise}\nOr on the website: {url}"))
        }
        Code::ConfirmInBrowser => match url {
            Some(url) => format!("Confirm it here: {url}"),
            None => "Open the website and confirm it there.".to_owned(),
        },
        Code::CreditReserved => format!("{} See what is running: blance requests", again()),
        Code::RateLimited | Code::Busy | Code::ProviderBusy | Code::ProviderUnreachable | Code::TooManyAttempts => {
            again()
        }
        Code::TooManyRunning => format!("{} See what is running: blance requests", again()),
        Code::ModelUnavailable | Code::ModelPaused => {
            format!("{} Or choose another model: blance models", again())
        }
        Code::ProviderTimeout => "Try again, or ask for a shorter answer.".to_owned(),
        Code::Internal => "Try again. If it happens again, send support this number.".to_owned(),
        Code::TokenInvalid => "Run: blance login".to_owned(),
        Code::InvalidApiKey => "Sign in again with `blance login`, or check BLANCE_API_KEY.".to_owned(),
        Code::KeyExpired => "Change its end on the website, or sign in again: blance login".to_owned(),
        Code::KeyPaused => format!("Let it run again: blance keys resume {KEY_NAME}"),
        Code::KeyBlocked | Code::AccountOnHold => return None,
        Code::ModelNotAllowed => {
            "Choose another model with -m, or allow this one for the key on the website.".to_owned()
        }
        Code::IpNotAllowed => "Allow this address for the key on the website.".to_owned(),
        Code::CountryNotSupported => "Choose a model of another maker: blance models".to_owned(),
        Code::ProviderRefused => "Change the question. Nothing was charged.".to_owned(),
        Code::ModelNotFound => "See them all: blance models".to_owned(),
        Code::ScopeMissing => {
            "Sign in again and allow it: blance login\nA token in BLANCE_TOKEN needs that right, too.".to_owned()
        }
        Code::CapRequired => "Say how much it may spend, for example --cap 50.000".to_owned(),
        Code::TooManyKeys => "Delete keys that are not used any more. See them all: blance keys".to_owned(),
        Code::VersionConflict => "Look at it and try again: blance keys".to_owned(),
        Code::AlreadyCreated => "See it on the website: blance keys reveal NAME".to_owned(),
        Code::RequestTooLarge => "Send less at once, for example smaller pictures.".to_owned(),
        Code::NotFound | Code::EndpointNotOffered | Code::MethodNotAllowed | Code::EncodingNotSupported => {
            "This program may be too old for the server. Run: blance update".to_owned()
        }
        Code::InvalidRequest | Code::FeatureNotOffered | Code::IdempotencyConflict => return None,
        code => code.info().fix.to_owned(),
    })
}

/// "in 12 seconds"
fn after(seconds: Option<u64>) -> String {
    match seconds {
        None | Some(0) => "in a moment".to_owned(),
        Some(1) => "in 1 second".to_owned(),
        Some(seconds @ 2..=119) => format!("in {seconds} seconds"),
        Some(seconds) => format!("in {} minutes", seconds.div_ceil(60)),
    }
}

#[cfg(test)]
mod tests {
    use blance_shapes::ErrorDetail;

    use super::*;

    fn refused(code: Code, retry_after: Option<u64>, url: Option<&str>) -> Refused {
        Refused {
            status: 400,
            code: code.as_str().to_owned(),
            message: "No.".to_owned(),
            param: None,
            detail: ErrorDetail { url: url.map(str::to_owned), ..ErrorDetail::default() },
            retry_after,
            should_retry: None,
            request_id: None,
        }
    }

    #[test]
    fn no_sentence_is_for_somebody_who_writes_programs() {
        for code in [
            Code::InvalidApiKey,
            Code::KeyExpired,
            Code::KeyPaused,
            Code::KeyCap,
            Code::BalanceExhausted,
            Code::CreditReserved,
            Code::RateLimited,
            Code::TooManyRunning,
            Code::NotFound,
            Code::EndpointNotOffered,
            Code::MethodNotAllowed,
            Code::InvalidRequest,
            Code::FeatureNotOffered,
            Code::RequestTimeout,
            Code::EncodingNotSupported,
            Code::ServicePaused,
            Code::Busy,
            Code::ProviderBusy,
            Code::Internal,
            Code::ScopeMissing,
            Code::CapRequired,
            Code::VersionConflict,
            Code::IdempotencyConflict,
            Code::AlreadyCreated,
            Code::TooManyAttempts,
        ] {
            let text = todo(&refused(code, None, None)).unwrap_or_default();
            for word in
                ["retry-after", "header", "_idr_micro", "Idempotency", "the id.", "scope", "POST", "message names"]
            {
                assert!(!text.contains(word), "{code}: {text}");
            }
        }
    }

    #[test]
    fn the_time_to_wait_is_said_when_the_server_knows_it() {
        let says = |seconds| todo(&refused(Code::RateLimited, seconds, None)).unwrap();
        assert_eq!(says(Some(12)), "Try again in 12 seconds.");
        assert_eq!(says(Some(1)), "Try again in 1 second.");
        assert_eq!(says(Some(121)), "Try again in 3 minutes.");
        assert_eq!(says(None), "Try again in a moment.");
    }

    #[test]
    fn a_page_that_repairs_it_is_named_beside_the_command() {
        let both = todo(&refused(Code::KeyCap, None, Some("https://x.example/k"))).unwrap();
        assert_eq!(both, "Raise it: blance keys cap NAME AMOUNT\nOr on the website: https://x.example/k");
        assert_eq!(
            todo(&refused(Code::BalanceExhausted, None, Some("https://x.example/m"))).unwrap(),
            "Add credit: https://x.example/m"
        );
    }
}
