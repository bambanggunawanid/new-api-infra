use blance_common::{Env, FromEnv, Origin, Problem, Reader, Secret};
use blance_vault::Masters;

use super::names::{self, NAMES};
use crate::backup::key::{Public, is_private};
use crate::release::{is_pinned, public_key_from};
use crate::state::Pins;

/// What this tool itself needs.
#[derive(Clone, Debug)]
pub struct Host {
    pub site: Origin,
    pub api: Origin,
    pub ops: Origin,
    /// `ghcr.io/<owner>/blance`, without a tag.
    pub image: String,
    pub pins: Pins,
    pub release_key: String,
    /// The public key that copies are encrypted to.
    pub backup_key: String,
    pub offsite: Option<String>,
    pub keep_days: u64,
    pub offsite_keep_days: u64,
    pub backup_heartbeat: Option<Secret<String>>,
    pub drill_heartbeat: Option<Secret<String>>,
    pub verify_key: Option<Secret<String>>,
    pub verify_model: Option<String>,
    pub reserved_ip: Option<String>,
    /// `tcp/9100`
    pub listeners: Vec<String>,
    pub min_spread_ms: u64,
    pub contacts: Contacts,
    /// Litestream runs.
    pub replica: bool,
    /// The bot's container runs.
    pub bot: bool,
}

/// The ways to tell a person that something is wrong.
#[derive(Clone, Debug, Default)]
pub struct Contacts {
    /// Token and chat of the operators' group.
    pub telegram: Option<(Secret<String>, String)>,
    pub watch_heartbeat: Option<Secret<String>>,
}

impl Contacts {
    /// Whatever can be read: a mistake elsewhere in the file must not silence the message about it.
    pub fn read(env: &Env) -> Self {
        let mut read = env.reader();
        let token = read.maybe::<BotToken>("TG_OPS_BOT_TOKEN").map(|t| Secret::new(t.0));
        let chat = read.maybe::<i64>("TG_OPS_CHAT_ID").map(|chat| chat.to_string());
        let watch_heartbeat = read.maybe::<Https>("WATCH_HEARTBEAT_URL").map(|url| Secret::new(url.0));
        Self { telegram: token.zip(chat), watch_heartbeat }
    }
}

/// Everything that can be said about a settings file.
#[derive(Debug)]
pub struct Report {
    pub problems: Vec<Problem>,
    pub warnings: Vec<String>,
    /// `None` when a needed value is missing or wrong.
    pub host: Option<Host>,
}

/// Checks every setting and how they fit together. Never repeats a value.
pub fn check(env: &Env) -> Report {
    let unknown = strangers(env);
    let mut warnings = Vec::new();
    let mut read = env.reader();
    let host = host(&mut read, env, &mut warnings);
    core(&mut read, env);
    payments(&mut read, env, &mut warnings);
    for (name, text) in unknown {
        read.problem(&name, &text);
    }
    match read.build(|| host.clone()) {
        Ok(host) => Report { problems: Vec::new(), warnings, host: Some(host) },
        Err(problems) => Report { problems, warnings, host: None },
    }
}

/// Names that nobody would read. Most are typing errors, so they stop a deploy.
fn strangers(env: &Env) -> Vec<(String, String)> {
    let known = |name: &str| NAMES.iter().any(|n| n.name == name);
    env.unused()
        .into_iter()
        .filter(|name| !known(name))
        .map(|name| {
            let text = match names::gone(name) {
                Some("nothing") => "is not used any more: remove the line".to_owned(),
                Some(new) => format!("is not used any more; its place took {new}"),
                None => {
                    let near = nearest(name).map(|n| format!(". Did you mean {n}")).unwrap_or_default();
                    format!("is not a setting{near}")
                }
            };
            (name.to_owned(), text)
        })
        .collect()
}

fn nearest(name: &str) -> Option<&'static str> {
    NAMES.iter().map(|n| (distance(name, n.name), n.name)).min().filter(|(d, _)| *d <= 2).map(|(_, n)| n)
}

fn distance(a: &str, b: &str) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.bytes().enumerate() {
        let mut corner = row[0];
        row[0] = i + 1;
        for (j, y) in b.bytes().enumerate() {
            let swap = corner + usize::from(x != y);
            corner = row[j + 1];
            row[j + 1] = swap.min(corner + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

fn host(read: &mut Reader<'_>, env: &Env, warnings: &mut Vec<String>) -> Option<Host> {
    let site = read.need::<Origin>("SITE_URL");
    let api = read.need::<Origin>("API_URL");
    let ops = read.need::<Origin>("OPS_URL");
    if let (Some(site), Some(api)) = (&site, &api)
        && api.host() != format!("api.{}", site.host().trim_start_matches("www."))
    {
        // nginx sends people there who use the wrong address, and the pages show it.
        read.problem("API_URL", "must be https://api. and the domain of SITE_URL without www");
    }
    if site.as_ref().is_some_and(|site| site.host() == "example.com") {
        read.problem("SITE_URL", "is still the example: write the address of your website");
    }
    let _ = read.need::<TunnelToken>("TUNNEL_TOKEN");
    let image = read.need::<Image>("CORE_IMAGE");
    let nginx = read.need::<Pin>("NGINX_PIN");
    let cloudflared = read.need::<Pin>("CLOUDFLARED_PIN");
    let litestream = read.maybe::<Pin>("LITESTREAM_PIN");
    let release_key = read.need::<ReleaseKey>("RELEASE_PUBLIC_KEY");
    let backup_key = read.need::<BackupKey>("BACKUP_AGE_RECIPIENT");
    let offsite = read.maybe::<String>("BACKUP_RCLONE_REMOTE");
    if offsite.is_none() {
        warnings.push("BACKUP_RCLONE_REMOTE is empty: copies exist only on this machine.".to_owned());
    }
    let keep_days = days(read, "BACKUP_KEEP_DAYS", 14);
    let offsite_keep_days = days(read, "BACKUP_REMOTE_KEEP_DAYS", 30);
    let heartbeat = |read: &mut Reader<'_>, name| read.maybe::<Https>(name).map(|url| Secret::new(url.0));
    let backup_heartbeat = heartbeat(read, "BACKUP_HEARTBEAT_URL");
    let _ = read.maybe::<Https>("WATCH_HEARTBEAT_URL");
    let drill_heartbeat = heartbeat(read, "DRILL_HEARTBEAT_URL");
    let verify_key = read.maybe::<Secret<String>>("VERIFY_API_KEY");
    let verify_model = read.maybe::<String>("VERIFY_MODEL");
    if verify_key.is_some() != verify_model.is_some() {
        read.problem("VERIFY_MODEL", "VERIFY_API_KEY and VERIFY_MODEL belong together: set both or none");
    } else if verify_key.is_none() {
        warnings.push("VERIFY_API_KEY and VERIFY_MODEL are empty: a deploy does not test a real answer.".to_owned());
    }
    let reserved_ip = read.maybe::<std::net::IpAddr>("RESERVED_PUBLIC_IP").map(|ip| ip.to_string());
    let listeners = read.maybe::<Vec<Listener>>("EXPECTED_WILDCARD_LISTENERS").unwrap_or_default();
    let min_spread_ms = read.or("SSE_MIN_SPREAD_MS", 100_u64);
    telegram(read, env, warnings);
    let replica = all_or_none(
        read,
        env,
        &["LITESTREAM_ACCESS_KEY_ID", "LITESTREAM_SECRET_ACCESS_KEY", "R2_ENDPOINT", "R2_BUCKET"],
    );
    let _ = read.maybe::<Https>("R2_ENDPOINT");
    if replica && litestream.is_none() && !env.has("LITESTREAM_PIN") {
        read.problem("LITESTREAM_PIN", "is missing; it is needed for the continuous copy");
    }
    if !replica {
        warnings.push("The continuous copy (Litestream) is off: up to 24 hours can be lost.".to_owned());
    }
    let pins = Pins {
        nginx: nginx?.0,
        cloudflared: cloudflared?.0,
        // Compose wants a value even for a service that does not run.
        litestream: litestream.map_or_else(|| "off".to_owned(), |pin| pin.0),
    };
    Some(Host {
        site: site?,
        api: api?,
        ops: ops?,
        image: image?.0,
        pins,
        release_key: release_key?.0,
        backup_key: backup_key?.0,
        offsite,
        keep_days,
        offsite_keep_days,
        backup_heartbeat,
        drill_heartbeat,
        verify_key,
        verify_model,
        reserved_ip,
        listeners: listeners.into_iter().map(|l| l.0).collect(),
        min_spread_ms,
        contacts: Contacts::read(env),
        replica,
        bot: env.has("TG_BOT_TOKEN") || env.has("TG_OPS_BOT_TOKEN"),
    })
}

fn telegram(read: &mut Reader<'_>, env: &Env, warnings: &mut Vec<String>) {
    let _ = read.maybe::<BotToken>("TG_OPS_BOT_TOKEN");
    let _ = read.maybe::<BotToken>("TG_BOT_TOKEN");
    let _ = read.maybe::<i64>("TG_OPS_CHAT_ID");
    if env.has("TG_OPS_BOT_TOKEN") != env.has("TG_OPS_CHAT_ID") {
        read.problem("TG_OPS_CHAT_ID", "TG_OPS_BOT_TOKEN and TG_OPS_CHAT_ID belong together: set both or none");
    } else if !env.has("TG_OPS_BOT_TOKEN") && !env.has("WATCH_HEARTBEAT_URL") {
        warnings.push(
            "Nobody hears about problems: set TG_OPS_BOT_TOKEN and TG_OPS_CHAT_ID, or WATCH_HEARTBEAT_URL.".to_owned(),
        );
    }
    if (env.has("TG_BOT_TOKEN") || env.has("TG_OPS_BOT_TOKEN")) && !env.has("BOT_SERVICE_TOKEN") {
        read.problem("BOT_SERVICE_TOKEN", "is missing; the bot signs in to the server with it");
    }
    if let Some(token) = read.maybe::<Secret<String>>("BOT_SERVICE_TOKEN")
        && token.expose().len() < 32
    {
        read.problem("BOT_SERVICE_TOKEN", "is too short: use the output of openssl rand -hex 32");
    }
    read.maybe::<bool>("BOT_CHAT");
}

fn core(read: &mut Reader<'_>, env: &Env) {
    let _ = read.need::<Masters>("CORE_MASTER_KEYS");
    read.maybe::<bool>("OPS_ALLOW_TAGGED_DEVICES");
    read.maybe::<bool>("BREACH_LIST");
    if let Some(zone) = read.maybe::<String>("TZ")
        && zone != "Asia/Jakarta"
    {
        read.problem("TZ", "write Asia/Jakarta: days, caps and backups count in that zone");
    }
    all_or_none(read, env, &["TURNSTILE_SITE_KEY", "TURNSTILE_SECRET_KEY"]);
    let mode = choice(read, "MAIL_MODE", &["off", "smtp", "http"]);
    let needed: &[&'static str] = match mode {
        "smtp" => &["MAIL_FROM", "SMTP_HOST"],
        "http" => &["MAIL_FROM", "MAIL_HTTP_URL", "MAIL_HTTP_TOKEN"],
        _ => &[],
    };
    needed_for(read, env, "MAIL_MODE", mode, needed);
    all_or_none(read, env, &["SMTP_USER", "SMTP_PASSWORD"]);
    read.maybe::<u16>("SMTP_PORT");
    read.maybe::<Https>("MAIL_HTTP_URL");
    read.maybe::<Https>("DOWNLOADS_URL");
}

// PAR-324: the same rules as the old check before a deploy.
fn payments(read: &mut Reader<'_>, env: &Env, warnings: &mut Vec<String>) {
    let provider = choice(read, "PAY_PROVIDER", &["none", "tripay", "duitku"]);
    let tripay = choice(read, "TRIPAY_MODE", &["sandbox", "production"]);
    let duitku = choice(read, "DUITKU_MODE", &["sandbox", "production"]);
    let oxapay = choice(read, "OXAPAY_MODE", &["sandbox", "production"]);
    choice(read, "DUITKU_SIGNATURE_VERSION", &["1", "2"]);
    match provider {
        "tripay" => {
            let names = ["TRIPAY_MERCHANT_CODE", "TRIPAY_API_KEY", "TRIPAY_PRIVATE_KEY", "TRIPAY_CHANNELS"];
            needed_for(read, env, "PAY_PROVIDER", provider, &names);
        }
        "duitku" => needed_for(read, env, "PAY_PROVIDER", provider, &["DUITKU_MERCHANT_CODE", "DUITKU_API_KEY"]),
        _ => {}
    }
    if let Some(channels) = read.maybe::<Vec<String>>("TRIPAY_CHANNELS")
        && !channels.iter().all(|c| c.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()))
    {
        read.problem("TRIPAY_CHANNELS", "write Tripay channel codes separated by commas, such as QRIS,BRIVA");
    }
    let crypto = read.or("CRYPTO_ENABLED", false);
    if crypto {
        needed_for(read, env, "CRYPTO_ENABLED", "true", &["OXAPAY_MERCHANT_KEY"]);
        if oxapay == "sandbox" {
            warnings.push("CRYPTO_ENABLED is on with OXAPAY_MODE=sandbox: customers get test invoices.".to_owned());
        }
    }
    if let Some(countries) = read.maybe::<Vec<String>>("CRYPTO_BLOCK_COUNTRIES")
        && !countries.iter().all(|c| c.len() == 2 && c.bytes().all(|b| b.is_ascii_uppercase()))
    {
        read.problem("CRYPTO_BLOCK_COUNTRIES", "write two-letter country codes separated by commas, such as ID");
    }
    if read.or("CRYPTO_ALLOW_UNKNOWN_COUNTRY", false) && crypto && oxapay == "production" {
        read.problem(
            "CRYPTO_ALLOW_UNKNOWN_COUNTRY",
            "is for a test without Cloudflare in front only: write false, or people in blocked countries get crypto",
        );
    }
    if (provider == "tripay" && tripay == "sandbox") || (provider == "duitku" && duitku == "sandbox") {
        warnings.push("Payments run in the sandbox: a test payment adds real credit.".to_owned());
    }
    if env.has("PAY_TEST_BASE_URLS") {
        if [tripay, duitku, oxapay].contains(&"production") {
            read.problem("PAY_TEST_BASE_URLS", "must be empty next to a provider in production mode");
        } else {
            warnings.push("PAY_TEST_BASE_URLS is set: payments go to test servers.".to_owned());
        }
    }
}

/// One of a few words. An empty setting means the first one.
fn choice(read: &mut Reader<'_>, name: &'static str, words: &[&'static str]) -> &'static str {
    let first = words.first().copied().unwrap_or_default();
    let Some(text) = read.maybe::<String>(name) else { return first };
    words.iter().copied().find(|w| *w == text).unwrap_or_else(|| {
        read.problem(name, &format!("write one of: {}", words.join(", ")));
        first
    })
}

fn needed_for(read: &mut Reader<'_>, env: &Env, name: &str, value: &str, needed: &[&str]) {
    for missing in needed.iter().filter(|n| !env.has(n)) {
        read.problem(missing, &format!("is missing; {name}={value} needs it"));
    }
}

/// Whether the group is set. Half a group is a mistake.
fn all_or_none(read: &mut Reader<'_>, env: &Env, group: &[&str]) -> bool {
    let set = group.iter().filter(|n| env.has(n)).count();
    if set > 0 && set < group.len() {
        for missing in group.iter().filter(|n| !env.has(n)) {
            read.problem(missing, &format!("is missing; {} belong together", group.join(", ")));
        }
    }
    set == group.len()
}

fn days(read: &mut Reader<'_>, name: &'static str, default: u64) -> u64 {
    let days = read.or(name, default);
    if !(1..=400).contains(&days) {
        read.problem(name, "write a number of days from 1 to 400");
    }
    days
}

/// A repository without tag or digest.
struct Image(String);

impl FromEnv for Image {
    fn from_env(text: &str) -> Result<Self, String> {
        let last = text.rsplit('/').next().unwrap_or_default();
        let plain = text.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"/.-_:".contains(&b));
        if plain && text.contains('/') && !last.is_empty() && !last.contains(':') {
            Ok(Self(text.to_owned()))
        } else {
            Err("write the image without a tag, such as ghcr.io/owner/blance".to_owned())
        }
    }
}

/// What Cloudflare gives out: base64 of JSON with account, tunnel and secret. Half of it would take the service off the
/// internet at the next restart of cloudflared.
struct TunnelToken;

impl FromEnv for TunnelToken {
    fn from_env(text: &str) -> Result<Self, String> {
        if text.contains(char::is_whitespace) {
            return Err("holds a whole command: keep only its last word, the text that begins with eyJ".to_owned());
        }
        let json = data_encoding::BASE64.decode(text.as_bytes()).ok();
        let json: serde_json::Value = json.and_then(|json| serde_json::from_slice(&json).ok()).unwrap_or_default();
        let has = |name| json.get(name).and_then(serde_json::Value::as_str).is_some_and(|value| !value.is_empty());
        if has("a") && has("t") && has("s") {
            Ok(Self)
        } else {
            Err("is not a whole token: copy it again from Cloudflare, Zero Trust, Networks, Tunnels".to_owned())
        }
    }
}

struct Pin(String);

impl FromEnv for Pin {
    fn from_env(text: &str) -> Result<Self, String> {
        // PAR-327, PAR-340: never a floating tag.
        if is_pinned(text) {
            Ok(Self(text.to_owned()))
        } else {
            Err("write version@sha256:digest, never a tag alone. docker buildx imagetools inspect <image>:<version> shows the digest".to_owned())
        }
    }
}

struct ReleaseKey(String);

impl FromEnv for ReleaseKey {
    fn from_env(text: &str) -> Result<Self, String> {
        public_key_from(text)
            .map(|_| Self(text.to_owned()))
            .map_err(|_| "copy the last line of minisign.pub".to_owned())
    }
}

struct BackupKey(String);

impl FromEnv for BackupKey {
    fn from_env(text: &str) -> Result<Self, String> {
        if is_private(text) {
            return Err("this is the private key. Remove it from this machine at once, make a new pair with \
                        blancectl env new-backup-key, and write the public one here"
                .to_owned());
        }
        Public::parse(text).map(|_| Self(text.to_owned())).ok_or_else(|| {
            "write the public key, which begins with age1. blancectl env new-backup-key makes a pair".to_owned()
        })
    }
}

struct Https(String);

impl FromEnv for Https {
    fn from_env(text: &str) -> Result<Self, String> {
        let fine = url::Url::parse(text).is_ok_and(|u| u.scheme() == "https" && u.host_str().is_some());
        if fine { Ok(Self(text.to_owned())) } else { Err("write an address that begins with https://".to_owned()) }
    }
}

struct BotToken(String);

impl FromEnv for BotToken {
    fn from_env(text: &str) -> Result<Self, String> {
        let fine = text.split_once(':').is_some_and(|(id, secret)| {
            !id.is_empty()
                && id.bytes().all(|b| b.is_ascii_digit())
                && secret.len() >= 30
                && secret.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        });
        if fine {
            Ok(Self(text.to_owned()))
        } else {
            Err("write the token as BotFather shows it, 123456:ABC…".to_owned())
        }
    }
}

struct Listener(String);

impl FromEnv for Listener {
    fn from_env(text: &str) -> Result<Self, String> {
        let fine = text
            .split_once('/')
            .is_some_and(|(kind, port)| matches!(kind, "tcp" | "udp") && port.parse::<u16>().is_ok_and(|p| p > 0));
        if fine { Ok(Self(text.to_owned())) } else { Err("write pairs such as tcp/9100,udp/51820".to_owned()) }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::release::tests::{Signer, digest};

    /// `{"a":"1","t":"2","s":"tunnel-secret"}`
    pub const TUNNEL: &str = "eyJhIjoiMSIsInQiOiIyIiwicyI6InR1bm5lbC1zZWNyZXQifQ==";

    /// A complete file, and the changes a test wants. An empty value removes the line.
    pub fn text(change: &[(&str, &str)]) -> String {
        let pin = |name: &str, n| format!("{name}@{}", digest(n));
        let (nginx, cloudflared) = (pin("1.30.9-alpine", 1), pin("2026.12.0", 2));
        let release_key = Signer::new().public();
        let backup_key = crate::backup::key::new_pair().1;
        let master = format!("1:{}", data_encoding::BASE64.encode(&[7; 32]));
        let mut all = vec![
            ("SITE_URL", "https://shop.test"),
            ("API_URL", "https://api.shop.test"),
            ("OPS_URL", "https://box.tail1234.ts.net:8443"),
            ("CORE_MASTER_KEYS", &master),
            ("TUNNEL_TOKEN", TUNNEL),
            ("CORE_IMAGE", "ghcr.io/someone/blance"),
            ("NGINX_PIN", &nginx),
            ("CLOUDFLARED_PIN", &cloudflared),
            ("RELEASE_PUBLIC_KEY", &release_key),
            ("BACKUP_AGE_RECIPIENT", &backup_key),
        ];
        for (name, value) in change {
            all.retain(|(n, _)| n != name);
            if !value.is_empty() {
                all.push((name, value));
            }
        }
        all.iter().map(|(name, value)| format!("{name}='{value}'\n")).collect()
    }

    pub fn report(change: &[(&str, &str)]) -> Report {
        check(&Env::parse(&text(change)))
    }

    fn problems(change: &[(&str, &str)]) -> Vec<String> {
        report(change).problems.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn the_smallest_complete_file_is_accepted() {
        let report = report(&[]);
        assert!(report.problems.is_empty(), "{:?}", report.problems);
        let host = report.host.unwrap();
        assert!(!host.replica && !host.bot);
        assert_eq!((host.keep_days, host.offsite_keep_days), (14, 30));
        assert_eq!(report.warnings.len(), 4, "{:?}", report.warnings);
    }

    /// PAR-324
    #[test]
    fn everything_that_is_missing_is_named_at_once() {
        let report = check(&Env::from_pairs([("MAIL_MODE", "smtp")]));
        let names: Vec<&str> = report.problems.iter().map(|p| p.name.as_str()).collect();
        for name in ["SITE_URL", "TUNNEL_TOKEN", "NGINX_PIN", "CORE_MASTER_KEYS", "MAIL_FROM", "SMTP_HOST"] {
            assert!(names.contains(&name), "{name} in {names:?}");
        }
    }

    #[test]
    fn a_token_that_would_stop_the_tunnel_is_refused() {
        assert!(problems(&[("TUNNEL_TOKEN", &TUNNEL[..20])])[0].contains("not a whole token"));
        let command = format!("cloudflared service install {TUNNEL}");
        assert!(problems(&[("TUNNEL_TOKEN", &command)])[0].contains("holds a whole command"));
        assert!(problems(&[("TUNNEL_TOKEN", "eyJhIjoiMSJ9")])[0].contains("not a whole token"));
    }

    #[test]
    fn the_address_of_the_api_follows_the_website() {
        assert!(problems(&[("API_URL", "https://models.shop.test")])[0].starts_with("API_URL: must be"));
        assert!(problems(&[("API_URL", "https://shop.test")])[0].starts_with("API_URL: must be"));
        assert!(problems(&[("SITE_URL", "https://www.shop.test")]).is_empty());
    }

    #[test]
    fn contacts_are_read_beside_a_broken_line() {
        let text = text(&[("TG_OPS_BOT_TOKEN", "1:abcdefghijklmnopqrstuvwxyz0123456789"), ("TG_OPS_CHAT_ID", "-5")]);
        let env = Env::parse(&format!("BROKEN LINE\n{text}"));
        assert!(check(&env).host.is_none());
        assert_eq!(Contacts::read(&env).telegram.unwrap().1, "-5");
    }

    /// PAR-327, PAR-340
    #[test]
    fn a_floating_tag_is_refused() {
        assert!(problems(&[("NGINX_PIN", "stable-alpine")])[0].starts_with("NGINX_PIN: write version@sha256"));
        assert!(problems(&[("CORE_IMAGE", "ghcr.io/someone/blance:latest")])[0].starts_with("CORE_IMAGE"));
    }

    #[test]
    fn a_private_backup_key_is_recognised() {
        let (key, _) = crate::backup::key::new_pair();
        let found = problems(&[("BACKUP_AGE_RECIPIENT", key.expose())]);
        assert!(found[0].contains("private key"), "{found:?}");
        assert!(!found[0].contains("AGE-SECRET"));
    }

    #[test]
    fn strange_names_are_explained() {
        let found = problems(&[("SMTP_HSOT", "x"), ("SESSION_SECRET", "x"), ("NODE_NAME", "x"), ("WHATEVER", "x")]);
        assert_eq!(
            found,
            [
                "NODE_NAME: is not used any more: remove the line",
                "SESSION_SECRET: is not used any more; its place took CORE_MASTER_KEYS",
                "SMTP_HSOT: is not a setting. Did you mean SMTP_HOST",
                "WHATEVER: is not a setting",
            ]
        );
    }

    #[test]
    fn groups_are_complete_or_empty() {
        assert_eq!(problems(&[("R2_BUCKET", "b")]).len(), 3);
        assert!(problems(&[("VERIFY_API_KEY", "k")])[0].contains("belong together"));
        assert!(problems(&[("TG_OPS_CHAT_ID", "-1001")])[0].contains("belong together"));
        assert!(problems(&[("TURNSTILE_SITE_KEY", "k")])[0].contains("TURNSTILE_SECRET_KEY"));
    }

    /// PAR-324
    #[test]
    fn payment_settings_fit_together() {
        assert_eq!(problems(&[("PAY_PROVIDER", "tripay")]).len(), 4);
        assert_eq!(problems(&[("PAY_PROVIDER", "duitku")]).len(), 2);
        assert!(problems(&[("PAY_PROVIDER", "paypal")])[0].contains("none, tripay, duitku"));
        let test_urls = [("PAY_TEST_BASE_URLS", "{}"), ("DUITKU_MODE", "production")];
        assert!(problems(&test_urls)[0].contains("must be empty"));
        let unknown = [
            ("CRYPTO_ENABLED", "true"),
            ("OXAPAY_MODE", "production"),
            ("OXAPAY_MERCHANT_KEY", "k"),
            ("CRYPTO_ALLOW_UNKNOWN_COUNTRY", "true"),
        ];
        assert!(problems(&unknown)[0].starts_with("CRYPTO_ALLOW_UNKNOWN_COUNTRY"));
    }

    #[test]
    fn no_value_is_ever_repeated() {
        let wrong = [("TG_BOT_TOKEN", "hunter2"), ("CORE_MASTER_KEYS", "hunter2"), ("BOT_SERVICE_TOKEN", "hunter2")];
        let found = problems(&wrong).join(" ");
        assert!(found.contains("TG_BOT_TOKEN") && found.contains("CORE_MASTER_KEYS") && found.contains("too short"));
        assert!(!found.contains("hunter2"));
    }
}
