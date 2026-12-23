//! Every form that changes something passes two checks that do not depend on each other: where it was sent from, and a
//! token that only our own page knows (35-security.md 6).

use blance_common::Origin;
use blance_vault::{Domain, Vault, same};
use data_encoding::BASE64URL_NOPAD;
use http::{HeaderMap, HeaderName, header};

/// Why a form was not accepted. 403, except for too many.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FormError {
    /// Another website sent it, or a program that does not say where it comes from.
    #[error("This form is out of date. Go back, reload the page and try again.")]
    WrongSource,
    #[error("This form is out of date. Go back, reload the page and try again.")]
    WrongToken,
    #[error("That was very fast. Wait a minute and try again.")]
    TooMany,
}

impl FormError {
    pub const fn status(self) -> u16 {
        match self {
            Self::WrongSource | Self::WrongToken => 403,
            Self::TooMany => 429,
        }
    }
}

/// Whether a request comes from a page of `own`. Browsers say so in `Sec-Fetch-Site`, `Origin` or both; what is said must
/// be right, and one of them must be there.
pub(crate) fn check_source(headers: &HeaderMap, own: &Origin) -> Result<(), FormError> {
    const FETCH_SITE: HeaderName = HeaderName::from_static("sec-fetch-site");
    let wrong = Err(FormError::WrongSource);
    let mut said = false;
    for origin in headers.get_all(header::ORIGIN) {
        if origin.as_bytes() != own.to_string().as_bytes() {
            return wrong;
        }
        said = true;
    }
    for site in headers.get_all(FETCH_SITE) {
        if site.as_bytes() != b"same-origin" {
            return wrong;
        }
        said = true;
    }
    if said { Ok(()) } else { wrong }
}

/// The token for a session or a visitor. It belongs to the row of the session, not to its cookie, so it stays right when
/// the cookie changes, and becomes worthless with the next sign-in.
pub(crate) fn token(vault: &Vault, owner: &str) -> String {
    BASE64URL_NOPAD.encode(&vault.mac(Domain::Csrf, owner.as_bytes()))
}

/// Also right for a page that was made just before the keys were renewed.
pub(crate) fn check_token(vault: &Vault, owner: &str, given: &str) -> Result<(), FormError> {
    let fits = vault
        .macs(Domain::Csrf, owner.as_bytes())
        .any(|mac| same(BASE64URL_NOPAD.encode(&mac).as_bytes(), given.as_bytes()));
    if fits { Ok(()) } else { Err(FormError::WrongToken) }
}

/// Where to go after signing in: a page of ours, or nothing. Everything that a browser could read as another website is
/// dropped.
pub fn return_to(wish: &str) -> Option<String> {
    const PAGES: [&str; 4] = ["/app", "/authorize", "/device", "/confirm"];
    let path = wish.split(['?', '#']).next().unwrap_or_default();
    let plain = wish.starts_with('/')
        && !wish.starts_with("//")
        && wish.len() <= 1_000
        && wish.bytes().all(|b| b.is_ascii_graphic() && b != b'\\')
        && !path.contains("//")
        && !path.contains('%')
        && !path.split('/').any(|part| part == "." || part == "..");
    let known =
        PAGES.iter().any(|page| path.strip_prefix(page).is_some_and(|rest| rest.is_empty() || rest.starts_with('/')));
    (plain && known).then(|| wish.to_owned())
}

#[cfg(test)]
mod tests {
    use blance_vault::{DataKey, Master, Masters};

    use super::*;

    fn from(list: &[(&str, &str)]) -> Result<(), FormError> {
        let mut headers = HeaderMap::new();
        for (name, value) in list {
            headers.append(HeaderName::from_bytes(name.as_bytes()).unwrap(), value.parse().unwrap());
        }
        check_source(&headers, &Origin::parse("https://example.test").unwrap())
    }

    #[test]
    fn a_form_comes_from_our_own_page_or_is_refused() {
        let origins = [
            None,
            Some("https://example.test"),
            Some("https://evil.test"),
            Some("null"),
            Some("http://example.test"),
            Some("https://example.test:8443"),
            Some("https://www.example.test"),
        ];
        let sites = [None, Some("same-origin"), Some("same-site"), Some("cross-site"), Some("none"), Some("odd")];
        for origin in origins {
            for site in sites {
                let list: Vec<_> =
                    origin.map(|o| ("origin", o)).into_iter().chain(site.map(|s| ("sec-fetch-site", s))).collect();
                let good = matches!(origin, None | Some("https://example.test"))
                    && matches!(site, None | Some("same-origin"))
                    && !list.is_empty();
                assert_eq!(from(&list).is_ok(), good, "{list:?}");
            }
        }
        assert!(from(&[("origin", "https://example.test"), ("origin", "https://evil.test")]).is_err());
        let door = Origin::parse("https://ops.example.test:8443").unwrap();
        for (origin, good) in [("https://ops.example.test:8443", true), ("https://ops.example.test", false)] {
            let headers = HeaderMap::from_iter([(header::ORIGIN, origin.parse().unwrap())]);
            assert_eq!(check_source(&headers, &door).is_ok(), good, "{origin}");
        }
    }

    #[test]
    fn a_token_belongs_to_one_owner() {
        let masters = Masters::new(Master::new(1, [1; 32]), Vec::new());
        let vault = Vault::open(&DataKey::first_set(&masters), &masters).unwrap();
        let mine = token(&vault, "s1");
        assert!(check_token(&vault, "s1", &mine).is_ok());
        for wrong in ["", "x", &token(&vault, "s2"), &mine[1..]] {
            assert_eq!(check_token(&vault, "s1", wrong), Err(FormError::WrongToken));
        }
    }

    #[test]
    fn nobody_is_sent_to_another_website_after_signing_in() {
        for good in [
            "/app",
            "/app/keys?state=paused",
            "/authorize?client_id=blance-cli&redirect_uri=http%3A%2F%2F127.0.0.1%3A1%2Fcallback",
            "/app/keys/key_1",
        ] {
            assert_eq!(return_to(good).as_deref(), Some(good));
        }
        for bad in [
            "",
            "app",
            "//evil.test",
            "/\\evil.test",
            "https://evil.test",
            "/%2f%2fevil.test",
            "/app/%2e%2e/x",
            "/app\r\nx: y",
            "/app//evil",
            "/app/../logout",
            "/logout",
            "/apparel",
            "/app keys",
            "javascript:alert(1)",
            "/app\\..\\",
            "/",
            "/app/\u{202e}x",
        ] {
            assert_eq!(return_to(bad), None, "{bad}");
        }
    }
}
