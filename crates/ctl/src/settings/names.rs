//! Every name that may stand in `.env`, and who gets its value.

/// A program that receives settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum To {
    /// `secrets/core.env`
    Core,
    /// `secrets/bot.env`
    Bot,
    /// The environment of cloudflared.
    Tunnel,
    /// The environment of Litestream.
    Litestream,
    /// This tool.
    Host,
}

/// One setting.
#[derive(Clone, Copy, Debug)]
pub struct Name {
    pub name: &'static str,
    pub to: &'static [To],
}

const fn name(name: &'static str, to: &'static [To]) -> Name {
    Name { name, to }
}

const CORE: &[To] = &[To::Core];
const HOST: &[To] = &[To::Host];
const LITESTREAM: &[To] = &[To::Litestream, To::Host];

/// The list of 80-server.md 1 A.
pub const NAMES: &[Name] = &[
    // Addresses
    name("SITE_URL", &[To::Core, To::Bot, To::Host]),
    name("API_URL", &[To::Core, To::Bot, To::Host]),
    name("OPS_URL", &[To::Core, To::Host]),
    name("TZ", &[To::Core, To::Bot]),
    // Secrets
    name("CORE_MASTER_KEYS", CORE),
    name("BOT_SERVICE_TOKEN", &[To::Core, To::Bot]),
    name("TUNNEL_TOKEN", &[To::Tunnel]),
    // Operators
    name("OPS_ALLOW_TAGGED_DEVICES", CORE),
    name("OPS_EMAIL", CORE),
    // Mail
    name("MAIL_MODE", CORE),
    name("MAIL_FROM", CORE),
    name("MAIL_REPLY_TO", CORE),
    name("SMTP_HOST", CORE),
    name("SMTP_PORT", CORE),
    name("SMTP_USER", CORE),
    name("SMTP_PASSWORD", CORE),
    name("MAIL_HTTP_URL", CORE),
    name("MAIL_HTTP_TOKEN", CORE),
    // Checks of people and passwords
    name("TURNSTILE_SITE_KEY", CORE),
    name("TURNSTILE_SECRET_KEY", CORE),
    name("BREACH_LIST", CORE),
    // Payments
    name("PAY_PROVIDER", CORE),
    name("TRIPAY_MODE", CORE),
    name("TRIPAY_MERCHANT_CODE", CORE),
    name("TRIPAY_API_KEY", CORE),
    name("TRIPAY_PRIVATE_KEY", CORE),
    name("TRIPAY_CHANNELS", CORE),
    name("DUITKU_MODE", CORE),
    name("DUITKU_MERCHANT_CODE", CORE),
    name("DUITKU_API_KEY", CORE),
    name("DUITKU_SIGNATURE_VERSION", CORE),
    name("CRYPTO_ENABLED", CORE),
    name("OXAPAY_MODE", CORE),
    name("OXAPAY_MERCHANT_KEY", CORE),
    name("CRYPTO_BLOCK_COUNTRIES", CORE),
    name("CRYPTO_ALLOW_UNKNOWN_COUNTRY", CORE),
    name("PAY_TEST_BASE_URLS", CORE),
    // Telegram. The bot talks to Telegram, and `watch` when the server is down. Core only learns that a group exists.
    name("TG_BOT_TOKEN", &[To::Bot]),
    name("TG_OPS_BOT_TOKEN", &[To::Bot, To::Host]),
    name("TG_OPS_CHAT_ID", &[To::Core, To::Bot, To::Host]),
    name("BOT_CHAT", &[To::Core, To::Bot]),
    // This tool
    name("RESERVED_PUBLIC_IP", HOST),
    name("EXPECTED_WILDCARD_LISTENERS", HOST),
    name("SSE_MIN_SPREAD_MS", HOST),
    name("VERIFY_API_KEY", HOST),
    name("VERIFY_MODEL", HOST),
    name("BACKUP_AGE_RECIPIENT", HOST),
    name("BACKUP_RCLONE_REMOTE", HOST),
    name("BACKUP_KEEP_DAYS", HOST),
    name("BACKUP_REMOTE_KEEP_DAYS", HOST),
    name("BACKUP_HEARTBEAT_URL", HOST),
    name("WATCH_HEARTBEAT_URL", HOST),
    name("DRILL_HEARTBEAT_URL", HOST),
    name("LITESTREAM_ACCESS_KEY_ID", LITESTREAM),
    name("LITESTREAM_SECRET_ACCESS_KEY", LITESTREAM),
    name("R2_ENDPOINT", LITESTREAM),
    name("R2_BUCKET", LITESTREAM),
    name("CORE_IMAGE", HOST),
    name("NGINX_PIN", HOST),
    name("CLOUDFLARED_PIN", HOST),
    name("LITESTREAM_PIN", HOST),
    name("RELEASE_PUBLIC_KEY", HOST),
    // The site tells people where to download the programs.
    name("DOWNLOADS_URL", CORE),
];

/// Names of the old gateway, and what took their place.
pub const GONE: &[(&str, &str)] = &[
    ("PUBLIC_HOSTNAME", "API_URL with the full address, https://api.example.com"),
    ("WEB_HOSTNAME", "SITE_URL with the full address, https://example.com"),
    ("NODE_NAME", "nothing"),
    ("NEW_API_TAG", "the digest that is given to blancectl deploy"),
    ("EDGE_PROXY_TAG", "NGINX_PIN"),
    ("CLOUDFLARED_TAG", "CLOUDFLARED_PIN"),
    ("BILLING_TAG", "nothing"),
    ("SESSION_SECRET", "CORE_MASTER_KEYS"),
    ("SESSION_COOKIE_SECURE", "nothing"),
    ("SESSION_COOKIE_TRUSTED_URL", "nothing"),
    ("TAILSCALE_HOSTNAME", "OPS_URL"),
    ("TEST_VIRTUAL_KEY", "VERIFY_API_KEY"),
    ("TEST_MODEL", "VERIFY_MODEL"),
    ("BILLING_GATEWAY_TOKEN", "nothing"),
    ("BILLING_SERVICE_USERNAME", "nothing"),
    ("BILLING_POLL_SECONDS", "nothing"),
    ("BILLING_LOG_LEVEL", "nothing"),
    ("BILLING_TEST_BASE_URLS", "PAY_TEST_BASE_URLS"),
    ("PAY_IDR_PER_USD", "prices in rupiah in the operator console"),
    ("PAY_PACKS_IDR", "Service, Settings in the operator console"),
    ("PAY_MIN_IDR", "Service, Settings in the operator console"),
    ("PAY_MAX_IDR", "Service, Settings in the operator console"),
    ("PAY_DAILY_MAX_IDR", "Service, Settings in the operator console"),
    ("PAY_MAX_OPEN_ORDERS", "Service, Settings in the operator console"),
    ("PAY_ORDER_TTL_MIN", "Service, Settings in the operator console"),
    ("PAY_TERMS_VERSION", "Service, Settings in the operator console"),
    ("CRYPTO_MIN_IDR", "Service, Settings in the operator console"),
    ("CRYPTO_NOTICE_VERSION", "Service, Settings in the operator console"),
    ("CRYPTO_PROVIDER", "nothing"),
    ("PAY_SANDBOX_SKIP_READBACK", "nothing"),
];

pub fn find(name: &str) -> Option<&'static Name> {
    NAMES.iter().find(|n| n.name == name)
}

pub fn gone(name: &str) -> Option<&'static str> {
    GONE.iter().find(|(old, _)| *old == name).map(|(_, new)| *new)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(to: To) -> Vec<&'static str> {
        NAMES.iter().filter(|n| n.to.contains(&to)).map(|n| n.name).collect()
    }

    #[test]
    fn every_name_stands_once() {
        let mut names: Vec<&str> = NAMES.iter().map(|n| n.name).chain(GONE.iter().map(|(old, _)| *old)).collect();
        let count = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), count);
        assert!(NAMES.iter().all(|n| !n.to.is_empty()));
    }

    #[test]
    fn secrets_of_the_host_reach_neither_core_nor_the_bot() {
        for name in all(To::Core).into_iter().chain(all(To::Bot)) {
            let hidden = ["TUNNEL_", "LITESTREAM_", "R2_", "BACKUP_", "RELEASE_", "VERIFY_", "WATCH_", "DRILL_"];
            assert!(!hidden.iter().any(|part| name.starts_with(part)), "{name}");
            assert!(!name.ends_with("_PIN") && name != "CORE_IMAGE", "{name}");
        }
        assert!(!all(To::Bot).iter().any(|n| n.starts_with("CORE_") || n.contains("TRIPAY") || n.contains("SMTP")));
        assert!(!all(To::Core).contains(&"TG_BOT_TOKEN"));
        assert_eq!(all(To::Tunnel), ["TUNNEL_TOKEN"]);
    }

    /// A name in `.env.example` that is on no list would be dropped without a word.
    #[test]
    fn every_name_of_the_example_file_is_on_a_list() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.env.example");
        let text = std::fs::read_to_string(path).unwrap();
        // Also names that are only shown as a comment: `# NAME=value`.
        let names: Vec<&str> = text
            .lines()
            .filter_map(|line| line.trim_start_matches(['#', ' ']).split_once('='))
            .map(|(name, _)| name)
            .filter(|n| n.len() > 1 && n.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_'))
            .filter(|n| *n != "KEY" && *n != "NAME")
            .collect();
        assert!(names.len() > 20, "{names:?}");
        for name in &names {
            assert!(find(name).is_some() || gone(name).is_some(), "{name} in .env.example is on no list");
        }
        if names.contains(&"SITE_URL") {
            let old: Vec<_> = names.iter().filter(|n| gone(n).is_some()).collect();
            assert!(old.is_empty(), "these names are not used any more: {old:?}");
            for n in NAMES {
                assert!(names.contains(&n.name), "{} is missing in .env.example", n.name);
            }
        }
    }
}
