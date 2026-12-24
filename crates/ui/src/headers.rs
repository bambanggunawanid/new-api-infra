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

/// Names and values. `private` is for everything behind a sign-in and forbids storing the page.
pub fn for_page(kind: Kind, private: bool) -> Vec<(&'static str, &'static str)> {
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
    let mut out = vec![
        ("content-security-policy", policy),
        // Not "no-referrer": with it browsers send `Origin: null` with a form of the page, and the check of its source fails.
        ("referrer-policy", "same-origin"),
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "DENY"),
        ("cross-origin-opener-policy", "same-origin"),
        ("strict-transport-security", "max-age=31536000"),
        // No page of ours asks for any of these, so no script on one of them ever can.
        ("permissions-policy", "camera=(), microphone=(), geolocation=(), payment=(), usb=()"),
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

    /// PAR-318
    #[test]
    fn par_318_every_kind_of_page_has_every_header() {
        for kind in [Kind::Page, Kind::BotCheck, Kind::Authorize] {
            let page = for_page(kind, true);
            for (name, says) in [
                ("x-content-type-options", "nosniff"),
                ("x-frame-options", "DENY"),
                ("referrer-policy", "same-origin"),
                ("strict-transport-security", "max-age=31536000"),
                ("x-robots-tag", "noindex"),
                ("cache-control", "no-store"),
            ] {
                assert_eq!(value(&page, name), Some(says), "{kind:?}");
            }
            assert!(
                value(&page, "permissions-policy").unwrap().starts_with("camera=(), microphone=(), geolocation=()")
            );
            // PAR-319: nothing inside a page counts as code or style, and nobody can put a page into a frame.
            let policy = value(&page, "content-security-policy").unwrap();
            assert!(
                !policy.contains("unsafe-") && !policy.contains("https:;") && !policy.contains('*')
                    || kind == Kind::Authorize
            );
            for rule in ["default-src 'none'", "frame-ancestors 'none'", "form-action 'self'", "style-src 'self'"] {
                assert!(policy.contains(rule), "{kind:?}: {rule}");
            }
        }
    }

    #[test]
    fn only_the_bot_check_opens_the_policy() {
        let page = for_page(Kind::Page, true);
        let policy = value(&page, "content-security-policy").unwrap();
        assert!(policy.contains("trusted-types blance") && !policy.contains("https://") && !policy.contains("unsafe"));
        assert_eq!(value(&page, "cache-control"), Some("no-store"));
        let check = for_page(Kind::BotCheck, false);
        let policy = value(&check, "content-security-policy").unwrap();
        assert!(policy.matches("https://challenges.cloudflare.com").count() == 2 && !policy.contains("trusted-types"));
        assert_eq!(value(&check, "cache-control"), None);
    }

    #[test]
    fn an_address_with_a_token_is_never_told_to_another_website() {
        assert_eq!(value(&for_page(Kind::Page, false), "referrer-policy"), Some("same-origin"));
        assert_eq!(value(&for_page(Kind::Authorize, true), "referrer-policy"), Some("same-origin"));
    }
}
