use std::net::IpAddr;
use std::time::Duration;

use blance_common::{Env, Origin, Problem, Reader, Secret};
use lettre::message::Mailbox;
use url::{Host, Url};

use crate::outgoing;
use crate::people::{breach, turnstile};

/// Settings: the addresses of our doors, the rules of the operators' network, mail, checks of new passwords and visitors.
#[derive(Clone, Debug)]
pub struct Config {
    /// `SITE_URL`: pages for customers. Every link that leaves the house begins with it, never with a request's `Host`, and
    /// forms are accepted only from there.
    pub site: Origin,
    /// `API_URL`: told to programs that sign in.
    pub api: Origin,
    /// `OPS_URL`: the operators' door.
    pub ops: Origin,
    /// `OPS_ALLOW_TAGGED_DEVICES`: an operator whose tailnet login is fixed may also come from a device that has a tag
    /// instead of a login.
    pub allow_tagged: bool,
    pub mail: MailWay,
    /// `OPS_EMAIL`, when no bot tells the operators: their notices go there.
    pub ops_email: Option<Mailbox>,
    pub turnstile: Option<TurnstileKeys>,
    /// `BREACH_LIST`: the address of the list of leaked passwords. `None`: new passwords are not looked up.
    pub breach_list: Option<String>,
    /// A wrong password is answered no earlier than this, so that no difference in the work behind it can be measured.
    pub answer_after: Duration,
    /// Only for builds that test.
    pub testing: Testing,
}

/// What a real server never does. [`Config::from_env`] leaves it empty.
#[derive(Clone, Debug, Default)]
pub struct Testing {
    /// Mail servers, checks and model providers may be on this machine, over plain http.
    pub may_be_local: bool,
    /// Certificates may be signed by these roots (DER).
    pub roots: Vec<Vec<u8>>,
}

/// How mail leaves the server: `MAIL_MODE`.
#[derive(Clone, Debug)]
pub enum MailWay {
    /// No mail: sign-up and password reset are closed and say so.
    Off,
    Smtp {
        from: From,
        server: SmtpServer,
    },
    /// `POST` of a JSON object, as several mail services take it.
    Http {
        from: From,
        url: String,
        token: Secret<String>,
    },
}

/// The sender of our mails.
#[derive(Clone, Debug)]
pub struct From {
    pub from: Mailbox,
    pub reply_to: Option<Mailbox>,
}

/// A mail server.
#[derive(Clone, Debug)]
pub struct SmtpServer {
    pub host: String,
    pub port: u16,
    pub tls: SmtpTls,
    pub login: Option<(String, Secret<String>)>,
}

/// How the connection to the mail server is protected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SmtpTls {
    /// From the first byte: port 465.
    Implicit,
    /// After a first plain exchange, and never without: every other port.
    StartTls,
    /// Not at all: only tests.
    Off,
}

/// The two keys of Cloudflare Turnstile.
#[derive(Clone, Debug)]
pub struct TurnstileKeys {
    pub site_key: String,
    pub secret: Secret<String>,
    /// Where tokens are checked.
    pub address: String,
}

impl Config {
    /// The three doors, without mail and without checks.
    pub const fn new(site: Origin, api: Origin, ops: Origin) -> Self {
        Self {
            site,
            api,
            ops,
            allow_tagged: false,
            mail: MailWay::Off,
            ops_email: None,
            turnstile: None,
            breach_list: None,
            answer_after: Duration::from_millis(250),
            testing: Testing { may_be_local: false, roots: Vec::new() },
        }
    }

    /// Reads the settings of the server, or says everything that is wrong with them.
    pub fn from_env(env: &Env) -> Result<Self, Vec<Problem>> {
        Self::from_env_with(env, Testing::default())
    }

    /// The same for builds that test: with [`Testing::may_be_local`] a mail server or service on this machine is accepted,
    /// and spoken to without encryption.
    pub fn from_env_with(env: &Env, testing: Testing) -> Result<Self, Vec<Problem>> {
        let mut read = env.reader();
        let (site, api, ops) = (read.need("SITE_URL"), read.need("API_URL"), read.need("OPS_URL"));
        let allow_tagged = read.or("OPS_ALLOW_TAGGED_DEVICES", false);
        let mail = mail_way(&mut read, env, testing.may_be_local);
        let ops_email = mailbox(&mut read, "OPS_EMAIL");
        let has_bot = read.maybe::<i64>("TG_OPS_CHAT_ID").is_some();
        let site_key = read.maybe::<String>("TURNSTILE_SITE_KEY");
        let secret = read.maybe::<Secret<String>>("TURNSTILE_SECRET_KEY");
        if site_key.is_some() != secret.is_some() {
            read.problem("TURNSTILE_SECRET_KEY", "belongs to TURNSTILE_SITE_KEY: set both or none");
        }
        if secret.as_ref().is_some_and(|secret| turnstile::is_for_tests(secret.expose())) {
            read.problem("TURNSTILE_SECRET_KEY", "is a key for tests, which lets everybody pass");
        }
        let breach_list = read.or("BREACH_LIST", true).then(|| breach::ADDRESS.to_owned());
        read.build(|| {
            let turnstile = site_key.zip(secret).map(|(site_key, secret)| TurnstileKeys {
                site_key,
                secret,
                address: turnstile::ADDRESS.to_owned(),
            });
            let ops_email = ops_email.filter(|_| !has_bot);
            let doors = Self::new(site?, api?, ops?);
            Some(Self { allow_tagged, mail: mail?, ops_email, turnstile, breach_list, testing, ..doors })
        })
    }

    /// Whether mail can be sent at all.
    pub const fn has_mail(&self) -> bool {
        !matches!(self.mail, MailWay::Off)
    }
}

fn mail_way(read: &mut Reader<'_>, env: &Env, may_be_local: bool) -> Option<MailWay> {
    let mode = read.or("MAIL_MODE", "off".to_owned());
    // Read in every mode, so that none of them counts as a typing error while mail is switched off.
    let from = mailbox(read, "MAIL_FROM");
    let reply_to = mailbox(read, "MAIL_REPLY_TO");
    let host = read.maybe::<String>("SMTP_HOST");
    let port = read.or("SMTP_PORT", 587u16);
    let user = read.maybe::<String>("SMTP_USER");
    let password = read.maybe::<Secret<String>>("SMTP_PASSWORD");
    let url = read.maybe::<String>("MAIL_HTTP_URL");
    let token = read.maybe::<Secret<String>>("MAIL_HTTP_TOKEN");
    let mut needs = |names: &[&str]| {
        for name in names.iter().filter(|name| !env.has(name)) {
            read.problem(name, &format!("is missing: MAIL_MODE is {mode}"));
        }
    };
    match mode.as_str() {
        "off" => Some(MailWay::Off),
        "smtp" => {
            needs(&["MAIL_FROM", "SMTP_HOST"]);
            if user.is_some() != password.is_some() {
                read.problem("SMTP_PASSWORD", "belongs to SMTP_USER: set both or none");
            }
            if port == 25 {
                read.problem("SMTP_PORT", "25 is for mail servers among themselves: use 587 or 465");
            }
            let host = host?;
            let is_local =
                may_be_local && (host == "localhost" || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()));
            let is_inside = host.parse::<IpAddr>().is_ok_and(|ip| !outgoing::is_public(ip));
            if !is_local && (is_inside || Host::parse(&host).is_err()) {
                read.problem("SMTP_HOST", "write the name of a mail server, such as smtp.example.com");
            }
            let tls = match port {
                _ if is_local => SmtpTls::Off,
                465 => SmtpTls::Implicit,
                _ => SmtpTls::StartTls,
            };
            let server = SmtpServer { host, port, tls, login: user.zip(password) };
            Some(MailWay::Smtp { from: From { from: from?, reply_to }, server })
        }
        "http" => {
            needs(&["MAIL_FROM", "MAIL_HTTP_URL", "MAIL_HTTP_TOKEN"]);
            let url = url?;
            if !may_be_local && !is_outside(&url) {
                read.problem("MAIL_HTTP_URL", "write a full address such as https://api.example.com/emails");
            }
            Some(MailWay::Http { from: From { from: from?, reply_to }, url, token: token? })
        }
        _ => {
            read.problem("MAIL_MODE", "write off, smtp or http");
            None
        }
    }
}

/// An https address that is not written as a number of our own network. Names are checked again with every connection.
fn is_outside(url: &str) -> bool {
    Url::parse(url).is_ok_and(|url| {
        url.scheme() == "https"
            && match url.host() {
                Some(Host::Domain(name)) => name.contains('.'),
                Some(Host::Ipv4(ip)) => outgoing::is_public(ip.into()),
                Some(Host::Ipv6(ip)) => outgoing::is_public(ip.into()),
                None => false,
            }
    })
}

fn mailbox(read: &mut Reader<'_>, name: &'static str) -> Option<Mailbox> {
    let text = read.maybe::<String>(name)?;
    let mailbox = text.parse().ok();
    if mailbox.is_none() {
        read.problem(name, "write an address such as Shop <no-reply@example.com>");
    }
    mailbox
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOORS: [(&str, &str); 3] = [
        ("SITE_URL", "https://example.com"),
        ("API_URL", "https://api.example.com"),
        ("OPS_URL", "https://ops.example.ts.net:8443"),
    ];

    fn read(list: &[(&str, &str)]) -> Result<Config, Vec<String>> {
        let env = Env::from_pairs(DOORS.into_iter().chain(list.iter().copied()));
        let config = Config::from_env(&env);
        assert_eq!(env.unused(), Vec::<&str>::new());
        config.map_err(|problems| problems.iter().map(ToString::to_string).collect())
    }

    #[test]
    fn without_mail_settings_the_site_runs_without_mail() {
        let config = read(&[]).unwrap();
        assert!(!config.has_mail() && config.turnstile.is_none() && !config.testing.may_be_local);
        assert_eq!(config.breach_list.as_deref(), Some(breach::ADDRESS));
        assert!(read(&[("BREACH_LIST", "off")]).unwrap().breach_list.is_none());
    }

    #[test]
    fn the_three_addresses_are_needed_and_every_missing_one_is_named() {
        let config = read(&[("OPS_ALLOW_TAGGED_DEVICES", "true")]).unwrap();
        assert!(config.allow_tagged && !read(&[]).unwrap().allow_tagged);
        assert_eq!(config.site.at("/app"), "https://example.com/app");
        let problems = Config::from_env(&Env::from_pairs([("API_URL", "https://api.example.com")])).unwrap_err();
        let names: Vec<&str> = problems.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["SITE_URL", "OPS_URL"]);
    }

    #[test]
    fn a_mail_server_is_always_encrypted() {
        let smtp =
            [("MAIL_MODE", "smtp"), ("MAIL_FROM", "Shop <no-reply@example.com>"), ("SMTP_HOST", "smtp.example.com")];
        for (port, tls) in [("465", SmtpTls::Implicit), ("587", SmtpTls::StartTls), ("2525", SmtpTls::StartTls)] {
            let list = [&smtp[..], &[("SMTP_PORT", port), ("SMTP_USER", "u"), ("SMTP_PASSWORD", "p")]].concat();
            let MailWay::Smtp { from, server } = read(&list).unwrap().mail else { panic!("not SMTP") };
            assert_eq!((server.tls, server.login.is_some(), from.from.name.as_deref()), (tls, true, Some("Shop")));
        }
        let wrong = |list: &[(&str, &str)]| read(&[&smtp[..], list].concat()).unwrap_err().join("; ");
        assert!(wrong(&[("SMTP_PORT", "25")]).contains("SMTP_PORT"));
        assert!(wrong(&[("SMTP_USER", "u")]).contains("both or none"));
        assert!(read(&[("MAIL_MODE", "smtp")]).unwrap_err().join(";").contains("SMTP_HOST: is missing"));
        let inside = [("MAIL_MODE", "smtp"), ("MAIL_FROM", "a@example.com"), ("SMTP_HOST", "10.0.0.5")];
        assert!(read(&inside).is_err());
    }

    #[test]
    fn a_test_build_may_talk_to_this_machine() {
        let env = Env::from_pairs([
            ("SITE_URL", "http://localhost:4000"),
            DOORS[1],
            DOORS[2],
            ("MAIL_MODE", "smtp"),
            ("MAIL_FROM", "a@example.com"),
            ("SMTP_HOST", "127.0.0.1"),
            ("SMTP_PORT", "40123"),
        ]);
        assert!(Config::from_env(&env).is_err());
        let config = Config::from_env_with(&env, Testing { may_be_local: true, roots: Vec::new() }).unwrap();
        assert!(matches!(config.mail, MailWay::Smtp { server: SmtpServer { tls: SmtpTls::Off, .. }, .. }));
    }

    #[test]
    fn a_mail_service_is_outside_and_https() {
        let http = |url| {
            read(&[
                ("MAIL_MODE", "http"),
                ("MAIL_FROM", "a@example.com"),
                ("MAIL_HTTP_TOKEN", "t"),
                ("MAIL_HTTP_URL", url),
            ])
        };
        assert!(http("https://api.example.com/emails").unwrap().has_mail());
        for bad in ["http://api.example.com", "https://localhost/x", "https://127.0.0.1/x", "https://[::1]/x", "x"] {
            assert!(http(bad).is_err(), "{bad}");
        }
        assert!(read(&[("MAIL_MODE", "http")]).unwrap_err().len() == 3);
        assert_eq!(read(&[("MAIL_MODE", "pigeon")]).unwrap_err(), ["MAIL_MODE: write off, smtp or http"]);
        assert!(read(&[("MAIL_FROM", "nobody")]).is_err());
    }

    #[test]
    fn operators_get_mail_only_without_a_bot() {
        assert!(read(&[("OPS_EMAIL", "ayu@example.com")]).unwrap().ops_email.is_some());
        assert!(read(&[("OPS_EMAIL", "ayu@example.com"), ("TG_OPS_CHAT_ID", "-1001")]).unwrap().ops_email.is_none());
    }

    #[test]
    fn a_test_key_of_turnstile_is_refused() {
        let keys = |secret| read(&[("TURNSTILE_SITE_KEY", "0x4AAA"), ("TURNSTILE_SECRET_KEY", secret)]);
        assert!(keys("0x4AAAAAAAsecret").unwrap().turnstile.is_some());
        assert!(keys("1x0000000000000000000000000000000AA").is_err());
        assert!(read(&[("TURNSTILE_SITE_KEY", "0x4AAA")]).is_err());
    }
}
