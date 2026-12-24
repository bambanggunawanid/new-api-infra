//! Errors about the owner's account at a provider: credit, spend limits, holds, billing.

use memchr::{memchr2_iter, memmem};

use crate::json::unescape;

/// How it is known that an error is about the owner's account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountSign {
    /// The type or the code of the error says so. Nothing in a request can make a provider write that.
    Name,
    /// Only its text begins with these words. Providers repeat what is wrong in a request, so a customer can have written
    /// them: they count for the account only when the request does not have them, see [`repeats`].
    Words(&'static str),
}

/// How an error text about the account begins, in lower case.
const BEGINNINGS: [&str; 4] = [
    "your credit balance is too low",
    "credit balance is too low",
    "you have reached your specified",
    "you have reached your api usage limits",
];

/// Whether an error is about the owner's account at the provider, whatever its HTTP status. Customers must not read
/// such a text.
pub fn about_account(kind: &str, code: &str, message: &str) -> Option<AccountSign> {
    let name = |name: &str| {
        matches!(
            name,
            "credit_balance_exhausted" | "organization_on_hold" | "insufficient_quota" | "linked_billing_required"
        ) || name.ends_with("_spend_limit_reached")
            || name.ends_with("_spend_limit_exceeded")
            || name.starts_with("billing_")
    };
    if name(kind) || name(code) {
        return Some(AccountSign::Name);
    }
    BEGINNINGS.into_iter().find(|words| begins(message.as_bytes(), words)).map(AccountSign::Words)
}

/// Whether a request has these words somewhere, in capital or small letters and also behind the escapes of JSON.
pub fn repeats(request: &[u8], words: &str) -> bool {
    // No other escape stands for a letter or a space.
    if memmem::find(request, b"\\u").is_some() {
        return has(unescape(request).as_bytes(), words);
    }
    has(request, words)
}

fn has(text: &[u8], words: &str) -> bool {
    let Some(first) = words.bytes().next() else { return false };
    memchr2_iter(first.to_ascii_lowercase(), first.to_ascii_uppercase(), text)
        .any(|at| text.get(at..).is_some_and(|rest| begins(rest, words)))
}

fn begins(text: &[u8], words: &str) -> bool {
    text.get(..words.len()).is_some_and(|start| start.eq_ignore_ascii_case(words.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn security_1_a_text_counts_only_where_it_begins_and_names_count_always() {
        for (message, sign) in [
            ("Your credit balance is too low to access the API.", Some(BEGINNINGS[0])),
            ("Credit balance is too low", Some(BEGINNINGS[1])),
            ("You have reached your specified API usage limits.", Some(BEGINNINGS[2])),
            ("You have reached your API usage limits: ask", Some(BEGINNINGS[3])),
            ("thinking: Input tag 'credit balance is too low' found using 'type' does not match", None),
            ("Invalid value: 'Your credit balance is too low'. Supported values are: 'low'.", None),
            ("", None),
        ] {
            assert_eq!(about_account("", "", message), sign.map(AccountSign::Words), "{message}");
        }
        for (kind, code) in [
            ("insufficient_quota", ""),
            ("billing_error", ""),
            ("x", "credit_balance_exhausted"),
            ("x", "organization_on_hold"),
            ("x", "linked_billing_required"),
            ("x", "enforced_spend_limit_reached"),
            ("x", "project_spend_limit_exceeded"),
        ] {
            assert_eq!(about_account(kind, code, ""), Some(AccountSign::Name), "{kind} {code}");
        }
        assert_eq!(about_account("invalid_request_error", "slow_down", "x"), None);
    }

    #[test]
    fn security_1_words_of_the_customer_are_found_however_they_are_written() {
        let words = BEGINNINGS[0];
        for request in [
            r#"{"Your credit balance is too low":1}"#,
            r#"{"messages":[{"content":"why does it say YOUR CREDIT balance is too low?"}]}"#,
            r#"{"\u0059our credit\u0020balance is too low":1}"#,
            "your credit balance is too low",
        ] {
            assert!(repeats(request.as_bytes(), words), "{request}");
        }
        for request in [r#"{"content":"your credit balance is too"}"#, r#"{"a":"\u00e9 your credit"}"#, ""] {
            assert!(!repeats(request.as_bytes(), words), "{request}");
        }
    }
}
