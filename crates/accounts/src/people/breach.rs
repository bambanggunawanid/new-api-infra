//! The list of leaked passwords (haveibeenpwned.com). Five characters of a hash leave the server, never the password.

use std::time::Duration;

use blance_common::Secret;
use data_encoding::HEXUPPER;
use sha1::{Digest as _, Sha1};

use super::hashing::Typed;
use crate::outgoing;

const PATIENCE: Duration = Duration::from_millis(1_500);
/// About 1,000 lines of 40 characters, twice over.
const MOST: usize = 256 << 10;

/// The public service.
pub const ADDRESS: &str = "https://api.pwnedpasswords.com";

/// What the list says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leak {
    Known,
    Unknown,
    /// No answer in time. The password is accepted then: the words that everybody tries are refused in any case.
    NoAnswer,
}

/// Asks the list.
pub struct BreachList {
    base: String,
    client: Option<reqwest::Client>,
}

impl BreachList {
    pub fn new(base: &str, may_be_local: bool) -> Self {
        Self { base: base.trim_end_matches('/').to_owned(), client: outgoing::client(PATIENCE, may_be_local) }
    }

    pub async fn ask(&self, password: &Typed) -> Leak {
        let hash = Secret::new(HEXUPPER.encode(&Sha1::digest(password.expose())));
        let (start, rest) = hash.expose().split_at(5);
        match self.lines(start).await {
            Some(lines) => {
                // Lines with 0 are only there to hide how long the answer is.
                let found = lines.lines().filter_map(|line| line.trim().split_once(':'));
                let known = found.into_iter().any(|(end, times)| end.eq_ignore_ascii_case(rest) && times.trim() != "0");
                if known { Leak::Known } else { Leak::Unknown }
            }
            None => {
                tracing::warn!("the list of leaked passwords did not answer");
                Leak::NoAnswer
            }
        }
    }

    async fn lines(&self, start: &str) -> Option<String> {
        let ask = self.client.as_ref()?.get(format!("{}/range/{start}", self.base));
        let answer = ask.header("add-padding", "true").header("user-agent", "password-check").send().await.ok()?;
        if answer.status() != http::StatusCode::OK {
            return None;
        }
        String::from_utf8(outgoing::read_all(answer, MOST).await?).ok()
    }
}
