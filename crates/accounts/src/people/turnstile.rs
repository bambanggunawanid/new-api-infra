//! Cloudflare Turnstile: whether a form was sent by a person. Checked here, never in the browser alone.

use std::time::Duration;

use blance_common::{Network, Secret, random_bytes};
use serde::Deserialize;

use super::outgoing;

const PATIENCE: Duration = Duration::from_secs(3);
const MOST: usize = 16 << 10;

/// The public service.
pub const ADDRESS: &str = "https://challenges.cloudflare.com/turnstile/v0/siteverify";

/// Secrets from Cloudflare's documentation that pass or refuse everybody.
pub(crate) fn is_for_tests(secret: &str) -> bool {
    ["1x00000000", "2x00000000", "3x00000000"].iter().any(|start| secret.starts_with(start))
}

/// The form a token was made for: `data-action` of the widget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    SignUp,
    SignIn,
    Forgot,
}

impl Action {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SignUp => "signup",
            Self::SignIn => "login",
            Self::Forgot => "forgot",
        }
    }
}

/// What the check says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    Passed,
    /// No token, a used or old one, or one from another page or site.
    Refused,
    /// Cloudflare did not answer.
    NoAnswer,
}

/// Asks Cloudflare.
pub struct Turnstile {
    address: String,
    secret: Secret<String>,
    /// The host in the address of our site.
    host: String,
    client: Option<reqwest::Client>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Answer {
    success: bool,
    hostname: String,
    action: String,
    #[serde(rename = "error-codes")]
    errors: Vec<String>,
}

impl Turnstile {
    pub fn new(address: &str, secret: Secret<String>, host: &str, may_be_local: bool) -> Self {
        let client = outgoing::client(PATIENCE, may_be_local);
        Self { address: address.to_owned(), secret, host: host.to_owned(), client }
    }

    pub async fn check(&self, token: &str, action: Action, net: &Network) -> Check {
        if token.is_empty() || token.len() > 2_048 {
            return Check::Refused;
        }
        // The same number twice: when the first answer is lost, the token counts as used by this very question.
        let number = uuid();
        for _ in 0..2 {
            if let Some(answer) = self.ask(token, &number, net).await {
                let ours = answer.hostname == self.host && answer.action == action.as_str();
                if answer.errors.iter().any(|error| error.ends_with("-input-secret")) {
                    tracing::error!("Turnstile does not accept TURNSTILE_SECRET_KEY");
                    return Check::NoAnswer;
                }
                return if answer.success && ours { Check::Passed } else { Check::Refused };
            }
        }
        tracing::warn!("Turnstile did not answer");
        Check::NoAnswer
    }

    async fn ask(&self, token: &str, number: &str, net: &Network) -> Option<Answer> {
        let ip = net.ip.to_string();
        let form = [
            ("secret", self.secret.expose().as_str()),
            ("response", token),
            ("remoteip", &ip),
            ("idempotency_key", number),
        ];
        let answer = self.client.as_ref()?.post(&self.address).form(&form).send().await.ok()?;
        if !answer.status().is_success() {
            return None;
        }
        serde_json::from_slice(&outgoing::read_all(answer, MOST).await?).ok()
    }
}

fn uuid() -> String {
    let mut bytes = random_bytes::<16>();
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    let hex = data_encoding::HEXLOWER.encode(&bytes);
    format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_have_the_form_that_is_asked_for() {
        let number = uuid();
        assert_eq!(number.len(), 36);
        assert_eq!(&number[14..15], "4");
        assert!("89ab".contains(&number[19..20]));
        assert!(is_for_tests("1x0000000000000000000000000000000AA") && !is_for_tests("0x4AAAAAAA"));
    }
}
