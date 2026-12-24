//! What a new user name, address and password must be like.

use blance_common::Secret;
use url::Host;

use super::hashing::Typed;
use crate::text::one_line;

/// At least this many characters. NIST asks for 15 when a password is the only factor; 12 is a compromise for customers.
pub const PASSWORD_LEAST: usize = 12;
pub const PASSWORD_MOST: usize = 128;
/// Passwords of operators.
pub const OPERATOR_PASSWORD_LEAST: usize = 15;

/// Names that would let somebody pass for us.
const RESERVED: [&str; 12] = [
    "admin",
    "root",
    "support",
    "billing",
    "help",
    "system",
    "operator",
    "api",
    "www",
    "security",
    "abuse",
    "postmaster",
];

/// Words that everybody tries first, alone or with numbers around them. One a line.
const COMMON: &str = include_str!("common_passwords.txt");

/// Rows of keys and of the alphabet: a part of one, forwards or backwards, is no password.
const ROWS: [&str; 5] = [
    "01234567890123456789012345678901234567890",
    "abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyz",
    "qwertyuiopasdfghjklzxcvbnmqwertyuiopasdfghjklzxcvbnm",
    "1234567890qwertyuiopasdfghjklzxcvbnm",
    "1q2w3e4r5t6y7u8i9o0p1q2w3e4r5t6y7u8i9o0p",
];

/// Why a user name is not possible.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NameProblem {
    #[error("Use 3 to 20 letters, digits, - or _.")]
    Form,
    #[error("That username is taken.")]
    Taken,
}

/// Why a password is not accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PasswordProblem {
    #[error("Use at least 12 characters. A sentence is easy to remember.")]
    TooShort,
    #[error("Use at least 15 characters.")]
    TooShortForOperator,
    #[error("Use at most 128 characters.")]
    TooLong,
    #[error("This password is one of the first that people try. Choose another one.")]
    Common,
    #[error("This password is mostly your username or e-mail address. Choose another one.")]
    HasName,
    #[error("This password is mostly the name of this site. Choose another one.")]
    HasBrand,
    #[error("This password appears in known data leaks. Choose another one.")]
    Leaked,
}

/// A user name as it is stored: lower case, letters of the English alphabet only, so that none looks like another one.
pub fn username(text: &str, brand: &str) -> Result<String, NameProblem> {
    let name = text.trim().to_ascii_lowercase();
    let fits = (3..=20).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        && name.starts_with(|c: char| c.is_ascii_alphanumeric());
    if !fits {
        return Err(NameProblem::Form);
    }
    // Ids begin like this. A name that looks like one would stand for somebody else where operators type either.
    if name.starts_with("usr_") {
        return Err(NameProblem::Taken);
    }
    let bare: String = name.chars().filter(char::is_ascii_alphanumeric).collect();
    let is_ours = !brand.is_empty() && bare.starts_with(&letters(brand)) && !letters(brand).is_empty();
    if RESERVED.contains(&bare.as_str()) || is_ours { Err(NameProblem::Taken) } else { Ok(name) }
}

/// A name for pages and mails: one line, at most 60 characters. `None`: too long.
pub fn display_name(text: &str) -> Option<String> {
    let name = one_line(text, 61);
    (name.chars().count() <= 60).then_some(name)
}

/// An address as it is stored and compared: lower case, the domain in the letters that mail servers use.
pub fn email(text: &str) -> Option<String> {
    let text = text.trim();
    let (local, domain) = text.rsplit_once('@')?;
    let local_fits = (1..=64).contains(&local.len())
        && local.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+/=?^_`{|}~.-".contains(&b))
        && !(local.starts_with('.') || local.ends_with('.') || local.contains(".."));
    // `Host::parse` also reads `ex%61mple.com`. One address has one spelling here.
    let is_plain = domain.chars().all(|c| !c.is_ascii() || c.is_ascii_alphanumeric() || c == '-' || c == '.');
    let Some(Host::Domain(domain)) = is_plain.then(|| Host::parse(domain).ok()).flatten() else { return None };
    let domain = domain.to_ascii_lowercase();
    let labels_fit = domain.split('.').all(|label| {
        (1..=63).contains(&label.len())
            && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !(label.starts_with('-') || label.ends_with('-'))
    });
    let ending_fits =
        domain.rsplit_once('.').is_some_and(|(_, end)| end.len() >= 2 && !end.bytes().all(|b| b.is_ascii_digit()));
    let whole = format!("{}@{domain}", local.to_lowercase());
    (local_fits && labels_fit && ending_fits && whole.len() <= 254).then_some(whole)
}

/// What somebody typed to sign in, in the one spelling that is looked up and counted.
pub(super) fn typed_name(text: &str) -> String {
    let name: String = text.trim().to_lowercase().chars().take(254).collect();
    email(&name).unwrap_or(name)
}

/// `a…@example.com`: enough to recognise one's own address.
pub fn masked(email: &str) -> String {
    match email.rsplit_once('@') {
        Some((local, domain)) => format!("{}…@{domain}", local.chars().take(1).collect::<String>()),
        None => "…".to_owned(),
    }
}

/// Everything about a new password that can be said without asking anybody.
pub fn password(typed: &Typed, least: usize, username: &str, email: &str, brand: &str) -> Result<(), PasswordProblem> {
    let count = typed.expose().chars().count();
    if count < least {
        let operator = least >= OPERATOR_PASSWORD_LEAST;
        return Err(if operator { PasswordProblem::TooShortForOperator } else { PasswordProblem::TooShort });
    }
    if count > PASSWORD_MOST || typed.is_too_long() {
        return Err(PasswordProblem::TooLong);
    }
    let lower = Secret::new(typed.expose().to_lowercase());
    let lower = lower.expose();
    let local = email.split('@').next().unwrap_or_default().to_lowercase();
    for name in [username.to_lowercase(), local] {
        let own = lower.matches(&name).count() * name.chars().count();
        if name.chars().count() >= 3 && own * 2 >= count {
            return Err(PasswordProblem::HasName);
        }
    }
    let core = Secret::new(letters(lower));
    let brand = letters(brand);
    if !brand.is_empty() && core.expose().replace(&brand, "").is_empty() && !core.expose().is_empty() {
        return Err(PasswordProblem::HasBrand);
    }
    if is_common(lower, core.expose()) { Err(PasswordProblem::Common) } else { Ok(()) }
}

fn letters(text: &str) -> String {
    text.chars().filter(|c| c.is_alphabetic()).flat_map(char::to_lowercase).collect()
}

fn is_common(lower: &str, core: &str) -> bool {
    let plain = Secret::new(lower.chars().filter(|c| c.is_alphanumeric()).collect::<String>());
    let plain = plain.expose();
    let backwards = Secret::new(plain.chars().rev().collect::<String>());
    let mut seen: Vec<char> = lower.chars().collect();
    seen.sort_unstable();
    seen.dedup();
    seen.len() <= 3
        || repeats(plain)
        || ROWS.iter().any(|row| row.contains(plain) || row.contains(backwards.expose()))
        || COMMON.lines().any(|word| {
            // "sayang123456789" and "passwordpassword" are the word again.
            !word.is_empty()
                && (plain == word || core == word || (!core.is_empty() && core.replace(word, "").is_empty()))
        })
}

/// "kopikopikopi", "abc123abc123": a short piece, again and again.
fn repeats(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    (1..=8.min(chars.len() / 2)).any(|piece| chars.iter().zip(&chars[piece..]).all(|(a, b)| a == b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn try_password(text: &str) -> Result<(), PasswordProblem> {
        password(&Typed::new(text), PASSWORD_LEAST, "budi_s", "budi.santoso@example.com", "BlanceAI")
    }

    #[test]
    fn user_names() {
        for (typed, stored) in [("Budi", "budi"), (" ayu-99 ", "ayu-99"), ("7eleven", "7eleven"), ("a_b", "a_b")] {
            assert_eq!(username(typed, "BlanceAI").as_deref(), Ok(stored));
        }
        for bad in ["", "ab", "-abc", "_abc", "a b c", "budi!", "bùdi", "аdmin", &"a".repeat(21)] {
            assert_eq!(username(bad, "BlanceAI"), Err(NameProblem::Form), "{bad}");
        }
        for ours in ["admin", "ad-min", "Support", "blanceai", "blance-ai", "blance_ai_help"] {
            assert_eq!(username(ours, "BlanceAI"), Err(NameProblem::Taken), "{ours}");
        }
        assert!(username("abcdef", "").is_ok());
    }

    #[test]
    fn a_shown_name_is_one_short_line() {
        assert_eq!(display_name(" Budi\n Santoso ").as_deref(), Some("Budi Santoso"));
        assert_eq!(display_name(&"x".repeat(60)).map(|name| name.len()), Some(60));
        assert_eq!(display_name(&"x".repeat(61)), None);
    }

    #[test]
    fn addresses() {
        for (typed, stored) in [
            ("Budi.S@Example.COM", "budi.s@example.com"),
            ("a+b@mail.example.co.id", "a+b@mail.example.co.id"),
            (" x@bücher.example ", "x@xn--bcher-kva.example"),
        ] {
            assert_eq!(email(typed).as_deref(), Some(stored));
        }
        for bad in [
            "",
            "budi",
            "budi@",
            "@example.com",
            "a@b",
            "a@b@example.com",
            "a b@example.com",
            "a@example..com",
            "a@-example.com",
            "a@127.0.0.1",
            "a@[::1]",
            "a..b@example.com",
            ".a@example.com",
            "a@example.com\r\nBcc: x@y.zz",
            "a@example.123",
            "a@ex%61mple.com",
            "a@example%2ecom",
            "\"a b\"@example.com",
            "a,b@example.com",
        ] {
            assert_eq!(email(bad), None, "{bad}");
        }
        assert_eq!(email(&format!("a@{}.example.com", "a".repeat(64))), None);
        assert_eq!(
            email(&format!("aaaaaaaaaa@{}com", format!("{}.", "a".repeat(60)).repeat(4))),
            None,
            "too long as a whole"
        );
        assert_eq!(masked("budi@example.com"), "b…@example.com");
        for (typed, name) in [
            (" Budi ", "budi"),
            ("Budi@BÜCHER.example", "budi@xn--bcher-kva.example"),
            ("budi@\u{ff45}xample.com", "budi@example.com"),
            ("Budi@ex%61mple.com", "budi@ex%61mple.com"),
        ] {
            assert_eq!(typed_name(typed), name, "every spelling of an address is counted as one");
        }
    }

    #[test]
    fn good_passwords_need_no_special_characters() {
        for good in [
            "kopi susu gula aren",
            "correct horse battery",
            "Tr0ub4dor&3xyz",
            "ジャカルタの夜は長い。とても",
            "9f2c71aa04be",
        ] {
            assert_eq!(try_password(good), Ok(()), "{good}");
        }
    }

    #[test]
    fn weak_passwords_are_named() {
        use PasswordProblem::*;
        for (bad, why) in [
            ("elevenchars", TooShort),
            ("aaaaaaaaaaaa", Common),
            ("121212121212", Common),
            ("123456789012", Common),
            ("210987654321", Common),
            ("qwertyuiop[]", Common),
            ("abcdefghijkl", Common),
            ("password1234", Common),
            ("P@ssw0rd!!!!", Common),
            ("sayangsayang", Common),
            ("katasandi2026", Common),
            ("kopikopikopi", Common),
            ("abc123abc123", Common),
            ("1q2w3e4r5t6y", Common),
            ("budi_s-12345", HasName),
            ("Budi.Santoso-1", HasName),
            ("BlanceAI2026", HasBrand),
            ("blance ai 1234", HasBrand),
        ] {
            assert_eq!(try_password(bad), Err(why), "{bad}");
        }
        assert_eq!(try_password(&"ab9 ".repeat(33)), Err(TooLong));
        let operator = |text: &str| password(&Typed::new(text), OPERATOR_PASSWORD_LEAST, "rina", "", "BlanceAI");
        assert_eq!(operator("tembok hijau kereta malam"), Ok(()));
        assert_eq!((operator("rinarinarinarina"), operator("aaaaaaaaaaaaaaaa")), (Err(HasName), Err(Common)));
        let operator = password(&Typed::new("kopi susu gula"), OPERATOR_PASSWORD_LEAST, "ayu", "", "BlanceAI");
        assert_eq!(operator, Err(TooShortForOperator));
    }
}
