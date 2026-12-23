//! The key of a model request, as it stands in the headers. Nothing here asks the database.

use blance_common::Secret;
use blance_vault::{Domain, Vault};
use http::{HeaderMap, HeaderName, HeaderValue, header};

use crate::{TokenKind, is_api_key, token_kind};

/// Why the headers hold no key that could be looked up. All of these are `invalid_api_key`; only the sentence differs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyProblem {
    /// No credential at all.
    Missing,
    /// `Authorization` and `x-api-key` hold two different keys of ours.
    TwoKeys,
    /// A token of a device or a script: those open account data and never pay.
    NotForModels,
    /// Something else, for example a key of a model maker, or one with a typing error.
    NotOurs,
}

impl KeyProblem {
    /// What the person who set up the program should read.
    pub const fn sentence(self) -> &'static str {
        match self {
            Self::Missing => {
                "No API key was sent. Send it as \"Authorization: Bearer sk-blc-...\" or as the header \"x-api-key\"."
            }
            Self::TwoKeys => {
                "Two different API keys were sent, one in Authorization and one in x-api-key. Send only one."
            }
            Self::NotForModels => {
                "This token opens account data, it does not pay for models. Use an API key that starts with sk-blc-."
            }
            Self::NotOurs => "This API key is not valid here. Copy the whole key again; it starts with sk-blc-.",
        }
    }
}

/// Reads the key from `Authorization: Bearer` or `x-api-key`. When both are there, the one that has our form counts: some
/// programs always send a second credential of their own.
pub fn read_api_key(headers: &HeaderMap) -> Result<Secret<String>, KeyProblem> {
    const X_API_KEY: HeaderName = HeaderName::from_static("x-api-key");
    let sent: Vec<&str> = headers
        .get_all(header::AUTHORIZATION)
        .iter()
        .map(|value| bearer(value).unwrap_or(""))
        .chain(headers.get_all(X_API_KEY).iter().map(|value| value.to_str().unwrap_or("").trim()))
        .collect();
    let mut ours = sent.iter().copied().filter(|text| is_api_key(text));
    match ours.next() {
        Some(key) if ours.all(|other| other == key) => Ok(Secret::new(key.to_owned())),
        Some(_) => Err(KeyProblem::TwoKeys),
        None if sent.is_empty() => Err(KeyProblem::Missing),
        None if sent.iter().any(|text| matches!(token_kind(text), Some(kind) if kind != TokenKind::ApiKey)) => {
            Err(KeyProblem::NotForModels)
        }
        None => Err(KeyProblem::NotOurs),
    }
}

/// The hashes under which a key can stand in `api_keys.lookup_hash`: the newest lookup key first.
pub fn key_hashes(vault: &Vault, key: &Secret<String>) -> Vec<[u8; 32]> {
    vault.macs(Domain::ApiKey, key.expose().as_bytes()).collect()
}

/// What follows `Bearer`, in any letter case and with any number of spaces.
fn bearer(value: &HeaderValue) -> Option<&str> {
    let (scheme, token) = value.to_str().ok()?.trim().split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then(|| token.trim())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::new_token;

    fn headers(list: &[(&str, &str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in list {
            headers.append(HeaderName::from_bytes(name.as_bytes()).unwrap(), value.parse().unwrap());
        }
        headers
    }

    fn read(list: &[(&str, &str)]) -> Result<String, KeyProblem> {
        read_api_key(&headers(list)).map(|key| key.expose().clone())
    }

    #[test]
    fn a_key_is_found_in_either_header() {
        let key = new_token(TokenKind::ApiKey).expose().clone();
        for value in [format!("Bearer {key}"), format!("bearer   {key} "), format!("BEARER {key}")] {
            assert_eq!(read(&[("authorization", &value)]).as_ref(), Ok(&key));
        }
        assert_eq!(read(&[("x-api-key", &key)]).as_ref(), Ok(&key));
        let old = format!("sk-{}", "a1B2".repeat(12));
        assert_eq!(read(&[("x-api-key", &old)]), Ok(old));
    }

    #[test]
    fn the_key_that_has_our_form_wins() {
        let key = new_token(TokenKind::ApiKey).expose().clone();
        let mine = format!("Bearer {key}");
        assert_eq!(read(&[("authorization", "Bearer sk-ant-oat01-abc"), ("x-api-key", &key)]).as_ref(), Ok(&key));
        assert_eq!(read(&[("authorization", &mine), ("x-api-key", "dummy")]).as_ref(), Ok(&key));
        assert_eq!(read(&[("authorization", &mine), ("x-api-key", &key)]).as_ref(), Ok(&key));
        let other = new_token(TokenKind::ApiKey).expose().clone();
        assert_eq!(read(&[("authorization", &mine), ("x-api-key", &other)]), Err(KeyProblem::TwoKeys));
        assert_eq!(read(&[("x-api-key", &key), ("x-api-key", &other)]), Err(KeyProblem::TwoKeys));
    }

    #[test]
    fn everything_else_is_refused_and_says_why() {
        let key = new_token(TokenKind::ApiKey).expose().clone();
        let basic = format!("Basic {key}");
        let device = format!("Bearer {}", new_token(TokenKind::Device).expose());
        let mut typo = key.clone().into_bytes();
        typo[20] = if typo[20] == b'x' { b'y' } else { b'x' };
        let typo = String::from_utf8(typo).unwrap();
        for (list, problem) in [
            (vec![], KeyProblem::Missing),
            (vec![("authorization", basic.as_str())], KeyProblem::NotOurs),
            (vec![("authorization", key.as_str())], KeyProblem::NotOurs),
            (vec![("authorization", "Bearer sk-proj-123")], KeyProblem::NotOurs),
            (vec![("x-api-key", typo.as_str())], KeyProblem::NotOurs),
            (vec![("authorization", device.as_str())], KeyProblem::NotForModels),
        ] {
            assert_eq!(read(&list), Err(problem), "{list:?}");
            assert!(problem.sentence().ends_with('.'));
        }
        let mut odd = HeaderMap::new();
        odd.insert(header::AUTHORIZATION, HeaderValue::from_bytes(b"Bearer \xff\xfe").unwrap());
        assert_eq!(read_api_key(&odd).err(), Some(KeyProblem::NotOurs));
    }
}
