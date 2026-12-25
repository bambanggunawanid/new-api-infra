//! Which links stay links.

/// Longer addresses are dropped: nobody types them, and one definition can be used thousands of times.
const MAX_TARGET: usize = 2048;

/// Returns the address if a link may lead there: http, https, mailto, a path on this site, or a place on this page.
pub fn safe_target(target: &str) -> Option<&str> {
    // Browsers drop tabs and line breaks inside an address, so `/<tab>/host` would leave the site.
    if target.len() > MAX_TARGET || target.chars().any(|c| c.is_whitespace() || crate::clean::is_unsafe(c)) {
        return None;
    }
    if target.starts_with('#') {
        return Some(target);
    }
    if let Some(rest) = target.strip_prefix('/') {
        // `//host` and `/\host` lead to another site.
        return (!rest.starts_with(['/', '\\'])).then_some(target);
    }
    ["https://", "http://", "mailto:"]
        .iter()
        .any(|scheme| {
            target.len() > scheme.len()
                && target.as_bytes()[..scheme.len()].eq_ignore_ascii_case(scheme.as_bytes())
                && !target[scheme.len()..].starts_with(['/', '\\'])
        })
        .then_some(target)
}

#[cfg(test)]
mod tests {
    use super::safe_target;

    #[test]
    fn only_harmless_addresses_stay() {
        for good in ["https://a.example/x?y=1#z", "HTTP://a.example", "mailto:a@b.example", "/docs/", "/", "#x", "#"] {
            assert_eq!(safe_target(good), Some(good));
        }
        for bad in [
            "",
            "javascript:alert(1)",
            "JaVaScRiPt:alert(1)",
            "java\nscript:alert(1)",
            "data:text/html,x",
            "file:///etc/passwd",
            "tg://resolve?domain=x",
            "vbscript:x",
            "//evil.example",
            "/\\evil.example",
            "/\t/evil.example",
            "https:evil.example",
            "https:///evil.example",
            "https://",
            "docs/page",
            "?x",
            "\u{1}javascript:x",
            "https://a.example/\u{202e}gpj.exe",
            "https://a.example/\u{200b}x",
        ] {
            assert_eq!(safe_target(bad), None, "{bad:?}");
        }
        assert_eq!(safe_target(&format!("https://{}", "a".repeat(3000))), None);
    }
}
