//! The form of everything a client sends in `Authorization`: API keys, tokens of devices and scripts, device codes.
//!
//! `sk-blc-` + 32 random characters + 6 characters checksum, all of 0-9, A-Z, a-z. The checksum catches typing errors
//! and cut-off copies before anybody asks the database, and lets scanners recognise a leaked key.

use blance_common::{Secret, random_base62};

const RANDOM: usize = 32;
const CHECKSUM: usize = 6;
const BASE62: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

/// What a token is, known from its first characters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TokenKind {
    /// Pays for model requests. Begins with `sk-` because many programs insist on it.
    ApiKey,
    /// A signed-in command line or desktop app; opens account data, never pays.
    Device,
    /// Made by hand for a script.
    Personal,
    /// Waits for approval in the device flow.
    DeviceCode,
}

impl TokenKind {
    pub const ALL: [Self; 4] = [Self::ApiKey, Self::Device, Self::Personal, Self::DeviceCode];

    pub const fn prefix(self) -> &'static str {
        match self {
            Self::ApiKey => "sk-blc-",
            Self::Device => "blc_at_",
            Self::Personal => "blc_pt_",
            Self::DeviceCode => "blc_dc_",
        }
    }
}

/// A new random token. 32 characters of 62 are 190 random bits.
pub fn new_token(kind: TokenKind) -> Secret<String> {
    let mut text = String::with_capacity(kind.prefix().len() + RANDOM + CHECKSUM);
    text.push_str(kind.prefix());
    text.push_str(&random_base62(RANDOM));
    let checksum = checksum(&text);
    text.push_str(&checksum);
    Secret::new(text)
}

/// Whether a text has the form of one of our tokens. This decides nothing about access; the lookup does.
pub fn token_kind(text: &str) -> Option<TokenKind> {
    let kind = TokenKind::ALL.into_iter().find(|kind| text.starts_with(kind.prefix()))?;
    let body = &text[kind.prefix().len()..];
    if body.len() != RANDOM + CHECKSUM || !body.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    let (covered, sum) = text.split_at(text.len() - CHECKSUM);
    (checksum(covered) == sum).then_some(kind)
}

/// A key from the gateway this system replaced: `sk-` and 48 letters and digits. Imported keys stay valid.
pub fn is_old_key(text: &str) -> bool {
    text.strip_prefix("sk-").is_some_and(|rest| rest.len() == 48 && rest.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// Whether a text could pay for model requests.
pub fn is_api_key(text: &str) -> bool {
    token_kind(text) == Some(TokenKind::ApiKey) || is_old_key(text)
}

/// What may be shown of a key: its first and last characters.
pub fn shown_parts(key: &str) -> (String, String) {
    let first = if key.starts_with(TokenKind::ApiKey.prefix()) { 11 } else { 7 };
    let first: String = key.chars().take(first).collect();
    let count = key.chars().count();
    let last: String = key.chars().skip(count.saturating_sub(4)).collect();
    (first, last)
}

fn checksum(text: &str) -> String {
    let mut number = crc32fast::hash(text.as_bytes());
    let mut out = [b'0'; CHECKSUM];
    for place in out.iter_mut().rev() {
        *place = BASE62[usize::try_from(number % 62).unwrap_or(0)];
        number /= 62;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use proptest::prelude::*;

    use super::*;

    #[test]
    fn a_new_key_has_the_documented_form() {
        let key = new_token(TokenKind::ApiKey);
        let text = key.expose();
        assert_eq!(text.len(), 45);
        assert!(text.starts_with("sk-blc-") && text[7..].bytes().all(|b| b.is_ascii_alphanumeric()));
        assert!(is_api_key(text));
        let (first, last) = shown_parts(text);
        assert_eq!((first.as_str(), last.as_str()), (&text[..11], &text[41..]));
    }

    #[test]
    fn every_kind_is_recognised_and_none_is_mistaken_for_another() {
        for kind in TokenKind::ALL {
            for _ in 0..500 {
                let token = new_token(kind);
                assert_eq!(token_kind(token.expose()), Some(kind));
                assert_eq!(is_api_key(token.expose()), kind == TokenKind::ApiKey);
            }
        }
        let many: HashSet<String> = (0..10_000).map(|_| new_token(TokenKind::ApiKey).expose().clone()).collect();
        assert_eq!(many.len(), 10_000);
    }

    #[test]
    fn keys_of_other_services_are_not_ours() {
        for foreign in [
            "",
            "sk-",
            "sk-ant-api03-0123456789abcdef0123456789abcdef0123456789abcdef",
            "sk-proj-0123456789abcdef0123456789abcdef0123456789abcdef",
            "sk-blc-",
            "sk-blc-0123456789ABCDEFGHIJKLMNOPQRSTUV000000",
            "Bearer sk-blc-0123456789ABCDEFGHIJKLMNOPQRSTUV",
        ] {
            assert!(!is_api_key(foreign), "{foreign}");
        }
        assert!(is_old_key(&format!("sk-{}", "a1".repeat(24))));
        assert!(!is_old_key(&format!("sk-{}", "a1".repeat(23))));
    }

    proptest! {
        #[test]
        fn a_typing_error_is_noticed_without_the_database(at in 7usize..45, wrong in "[0-9A-Za-z]") {
            let key = new_token(TokenKind::ApiKey).expose().clone();
            prop_assume!(key[at..=at] != wrong);
            let mut typed = key;
            typed.replace_range(at..=at, &wrong);
            prop_assert_eq!(token_kind(&typed), None);
        }

        #[test]
        fn any_text_can_be_asked_about(text in "\\PC{0,80}") {
            let _ = (token_kind(&text), is_api_key(&text), shown_parts(&text));
        }
    }
}
