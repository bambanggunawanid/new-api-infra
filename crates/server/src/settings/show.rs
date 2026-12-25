use std::fmt::Write as _;

use blance_common::Env;

/// Settings whose value anybody at the machine may read. A name that is not here is shown as set or not set, so a new
/// secret can never slip through.
const OPEN: &[&str] = &[
    "SITE_URL",
    "API_URL",
    "OPS_URL",
    "TZ",
    "OPS_ALLOW_TAGGED_DEVICES",
    "MAIL_MODE",
    "MAIL_FROM",
    "MAIL_REPLY_TO",
    "SMTP_HOST",
    "SMTP_PORT",
    "MAIL_HTTP_URL",
    "TURNSTILE_SITE_KEY",
    "BREACH_LIST",
    "PAY_PROVIDER",
    "TRIPAY_MODE",
    "TRIPAY_MERCHANT_CODE",
    "TRIPAY_CHANNELS",
    "DUITKU_MODE",
    "DUITKU_MERCHANT_CODE",
    "DUITKU_SIGNATURE_VERSION",
    "CRYPTO_ENABLED",
    "OXAPAY_MODE",
    "CRYPTO_BLOCK_COUNTRIES",
    "CRYPTO_ALLOW_UNKNOWN_COUNTRY",
    "PAY_TEST_BASE_URLS",
    "BOT_CHAT",
    "DOWNLOADS_URL",
    "BLANCE_SLOT",
    "BLANCE_PUBLIC_BIND",
    "BLANCE_OPS_BIND",
    "BLANCE_INTERNAL_BIND",
    "BLANCE_TRUSTED_PROXY",
    "BLANCE_OPS_PROXY",
];

/// The rest of the names of `core.env`.
const CLOSED: &[&str] = &[
    "CORE_MASTER_KEYS",
    "BOT_SERVICE_TOKEN",
    "OPS_EMAIL",
    "SMTP_USER",
    "SMTP_PASSWORD",
    "MAIL_HTTP_TOKEN",
    "TURNSTILE_SECRET_KEY",
    "TRIPAY_API_KEY",
    "TRIPAY_PRIVATE_KEY",
    "DUITKU_API_KEY",
    "OXAPAY_MERCHANT_KEY",
    "TG_OPS_CHAT_ID",
];

/// `show-config`: every setting this server knows, secrets as `(set)`.
pub fn show(env: &Env) -> String {
    let mut read = env.reader();
    let mut out = String::new();
    for name in OPEN {
        let value = read.maybe::<String>(name).unwrap_or_else(|| "(not set)".to_owned());
        let _ = writeln!(out, "{name}={value}");
    }
    for name in CLOSED {
        let _ = writeln!(out, "{name}={}", if read.maybe::<String>(name).is_some() { "(set)" } else { "(not set)" });
    }
    drop(read);
    for name in env.unused() {
        let _ = writeln!(out, "{name}=(set, but not a setting of this server)");
    }
    for problem in env.problems() {
        let _ = writeln!(out, "Wrong: {problem}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_is_only_said_to_be_set() {
        let env =
            Env::from_pairs([("SITE_URL", "https://example.com"), ("SMTP_PASSWORD", "hunter2"), ("NEW_KEY", "xyz")]);
        let text = show(&env);
        assert!(text.contains("SITE_URL=https://example.com\n") && text.contains("SMTP_PASSWORD=(set)\n"));
        assert!(text.contains("OXAPAY_MERCHANT_KEY=(not set)\n") && text.contains("NEW_KEY=(set, but not"));
        assert!(!text.contains("hunter2") && !text.contains("xyz"));
        assert!(!OPEN.iter().any(|name| CLOSED.contains(name)));
    }
}
