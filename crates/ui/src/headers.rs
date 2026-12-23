//! The security headers of a page. Every answer with HTML takes them from here.

/// Pages that need a little more than the others.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Page,
    /// Sign-up, reset and, when asked, sign-in: the bot check runs a script of Cloudflare in a frame.
    BotCheck,
    /// `/authorize`: its form ends at a program on the visitor's own computer.
    Authorize,
}

/// Names and values. `secret_in_address` is for pages whose address carried a token; `private` is for everything behind a
/// sign-in and forbids storing the page.
pub fn for_page(kind: Kind, secret_in_address: bool, private: bool) -> Vec<(&'static str, &'static str)> {
    let policy = match kind {
        Kind::Page => {
            "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; font-src 'self'; \
             connect-src 'self'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'; \
             require-trusted-types-for 'script'; trusted-types blance"
        }
        Kind::BotCheck => {
            "default-src 'none'; script-src 'self' https://challenges.cloudflare.com; style-src 'self'; \
             img-src 'self' data:; font-src 'self'; connect-src 'self'; frame-src https://challenges.cloudflare.com; \
             form-action 'self'; frame-ancestors 'none'; base-uri 'none'"
        }
        Kind::Authorize => {
            "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; font-src 'self'; \
             connect-src 'self'; form-action 'self' http://127.0.0.1:*; frame-ancestors 'none'; base-uri 'none'; \
             require-trusted-types-for 'script'; trusted-types blance"
        }
    };
    // Not "no-referrer": with it browsers send `Origin: null` with a form of the page, and the check of its source fails.
    let referrer =
        if secret_in_address || kind == Kind::Authorize { "same-origin" } else { "strict-origin-when-cross-origin" };
    let mut out = vec![
        ("content-security-policy", policy),
        ("referrer-policy", referrer),
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "DENY"),
        ("cross-origin-opener-policy", "same-origin"),
        ("strict-transport-security", "max-age=31536000"),
    ];
    if private {
        out.push(("cache-control", "no-store"));
        out.push(("x-robots-tag", "noindex"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(headers: &[(&str, &'static str)], name: &str) -> Option<&'static str> {
        headers.iter().find(|h| h.0 == name).map(|h| h.1)
    }

    #[test]
    fn only_the_bot_check_opens_the_policy() {
        let page = for_page(Kind::Page, false, true);
        let policy = value(&page, "content-security-policy").unwrap();
        assert!(policy.contains("trusted-types blance") && !policy.contains("https://") && !policy.contains("unsafe"));
        assert_eq!(value(&page, "cache-control"), Some("no-store"));
        let check = for_page(Kind::BotCheck, false, false);
        let policy = value(&check, "content-security-policy").unwrap();
        assert!(policy.matches("https://challenges.cloudflare.com").count() == 2 && !policy.contains("trusted-types"));
        assert_eq!(value(&check, "cache-control"), None);
    }

    #[test]
    fn an_address_with_a_token_is_never_told_to_another_website() {
        assert_eq!(value(&for_page(Kind::Page, true, true), "referrer-policy"), Some("same-origin"));
        assert_eq!(value(&for_page(Kind::Authorize, false, true), "referrer-policy"), Some("same-origin"));
    }
}
