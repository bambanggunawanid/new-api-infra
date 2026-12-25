//! The two ways out: a mail server (SMTP) and a mail service (HTTP).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use blance_common::{Ms, Secret};
use lettre::message::header::{Header, HeaderName, HeaderValue};
use lettre::message::{Mailbox, MultiPart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Certificate, CertificateStore, Tls, TlsParameters};
use lettre::transport::smtp::extension::ClientId;
use lettre::transport::smtp::{AsyncSmtpTransport, PoolConfig};
use lettre::{AsyncTransport as _, Message, Tokio1Executor};
use serde_json::json;
use tokio::sync::Mutex;
use tokio::time::Instant;

use super::{Fate, Letter};
use crate::config::{Config, From, MailWay, SmtpServer, SmtpTls, Testing};
use crate::outgoing;

/// For one mail, connecting included. Shorter than the lease of the outbox.
const PATIENCE: Duration = Duration::from_secs(20);
/// After this the name of the mail server is looked up again.
const FRESH: Duration = Duration::from_secs(600);

type Transport = AsyncSmtpTransport<Tokio1Executor>;

/// How mail leaves this server.
pub(crate) enum Post {
    Off,
    Smtp(Box<Smtp>),
    Http(Box<Service>),
}

impl Post {
    pub(super) fn new(config: &Config) -> Self {
        match &config.mail {
            MailWay::Off => Self::Off,
            MailWay::Smtp { from, server } => Self::Smtp(Box::new(Smtp {
                from: from.clone(),
                server: server.clone(),
                site: config.site.host().to_owned(),
                testing: config.testing.clone(),
                open: Mutex::default(),
                turn: AtomicUsize::new(0),
            })),
            MailWay::Http { from, url, token } => Self::Http(Box::new(Service {
                from: from.clone(),
                url: url.clone(),
                token: token.clone(),
                client: outgoing::client(PATIENCE, config.testing.may_be_local),
            })),
        }
    }

    /// Sends one mail. Never takes longer than [`PATIENCE`].
    pub(super) async fn send(&self, letter: &Letter, at: Ms) -> Fate {
        let sent = async {
            match self {
                Self::Off => Fate::Later("mail is switched off".to_owned()),
                Self::Smtp(smtp) => smtp.send(letter, at).await,
                Self::Http(service) => service.send(letter).await,
            }
        };
        tokio::time::timeout(PATIENCE, sent).await.unwrap_or_else(|_| Fate::Later("no answer in time".to_owned()))
    }
}

/// A mail server.
pub(crate) struct Smtp {
    from: From,
    server: SmtpServer,
    site: String,
    testing: Testing,
    open: Mutex<Option<Open>>,
    /// Which address of the server is next, when it has several.
    turn: AtomicUsize,
}

/// Connections to one address of the mail server.
#[derive(Clone)]
struct Open {
    since: Instant,
    transport: Transport,
    /// How many addresses the name of the server has.
    addresses: usize,
}

/// Says that a program wrote this: no answers like "I am on holiday".
#[derive(Clone)]
struct AutoSubmitted;

impl Header for AutoSubmitted {
    fn name() -> HeaderName {
        HeaderName::new_from_ascii_str("Auto-Submitted")
    }

    fn parse(_: &str) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        Ok(Self)
    }

    fn display(&self) -> HeaderValue {
        HeaderValue::new(Self::name(), "auto-generated".to_owned())
    }
}

impl Smtp {
    async fn send(&self, letter: &Letter, at: Ms) -> Fate {
        let message = match self.message(letter, at) {
            Ok(message) => message,
            Err(why) => return Fate::Never(why),
        };
        let mut tried = 0;
        loop {
            let Open { transport, addresses, .. } = match self.open().await {
                Ok(open) => open,
                Err(why) => return Fate::Later(why),
            };
            let Err(error) = transport.send(message.clone()).await else { return Fate::Accepted };
            let code = error.status().map(u16::from);
            if code.is_none() {
                // The connection, not the mail: look the server up again and try its next address.
                *self.open.lock().await = None;
                self.turn.fetch_add(1, Ordering::Relaxed);
            }
            tried += 1;
            // At a closed door nothing was sent yet, so the mail need not wait for its next turn in the outbox.
            if tried >= addresses || !is_closed(&error) {
                return judge(code, error.to_string());
            }
        }
    }

    fn message(&self, letter: &Letter, at: Ms) -> Result<Message, String> {
        let to: Mailbox = letter.to.parse().map_err(|_| "not an address".to_owned())?;
        let sent = UNIX_EPOCH + Duration::from_millis(u64::try_from(at.get()).unwrap_or(0));
        let mut message = Message::builder().from(self.from.from.clone()).to(to).subject(letter.subject.as_str());
        if let Some(reply_to) = &self.from.reply_to {
            message = message.reply_to(reply_to.clone());
        }
        message
            .date(SystemTime::max(sent, UNIX_EPOCH))
            // Sent twice after a crash, a mail program shows it once.
            .message_id(Some(format!("<{}@{}>", letter.id, self.site)))
            .header(AutoSubmitted)
            .multipart(MultiPart::alternative_plain_html(letter.text.clone(), letter.html.clone()))
            .map_err(|error| error.to_string())
    }

    /// The open connections, or new ones to an address that was checked just now.
    async fn open(&self) -> Result<Open, String> {
        let mut open = self.open.lock().await;
        if let Some(open) = open.as_ref()
            && open.since.elapsed() < FRESH
        {
            return Ok(open.clone());
        }
        let server = &self.server;
        let addresses = outgoing::look_up(&server.host, server.port, self.testing.may_be_local).await?;
        let address = addresses[self.turn.load(Ordering::Relaxed) % addresses.len()];
        let tls = match server.tls {
            SmtpTls::Off => Tls::None,
            SmtpTls::Implicit => Tls::Wrapper(self.tls()?),
            SmtpTls::StartTls => Tls::Required(self.tls()?),
        };
        let mut transport = Transport::builder_dangerous(address.ip().to_string())
            .port(server.port)
            .tls(tls)
            .timeout(Some(PATIENCE / 2))
            .hello_name(ClientId::Domain(self.site.clone()))
            .pool_config(PoolConfig::new().max_size(4).idle_timeout(Duration::from_secs(30)));
        if let Some((user, password)) = &server.login {
            transport = transport.credentials(Credentials::new(user.clone(), password.expose().clone()));
        }
        let new = Open { since: Instant::now(), transport: transport.build(), addresses: addresses.len() };
        *open = Some(new.clone());
        Ok(new)
    }

    /// The certificate must be for the name in the settings, not for the number that was connected to.
    fn tls(&self) -> Result<TlsParameters, String> {
        let mut tls = TlsParameters::builder(self.server.host.clone()).certificate_store(CertificateStore::WebpkiRoots);
        for root in &self.testing.roots {
            tls = tls.add_root_certificate(Certificate::from_der(root.clone()).map_err(|error| error.to_string())?);
        }
        tls.build_rustls().map_err(|error| error.to_string())
    }
}

/// Nobody listens at this address, or no way leads there. An address that is only silent has used up most of [`PATIENCE`].
fn is_closed(error: &lettre::transport::smtp::Error) -> bool {
    use std::io::ErrorKind::{ConnectionRefused, HostUnreachable, NetworkUnreachable};
    let inner = std::error::Error::source(error).and_then(|inner| inner.downcast_ref::<std::io::Error>());
    inner.is_some_and(|error| matches!(error.kind(), ConnectionRefused | HostUnreachable | NetworkUnreachable))
}

/// What the answer of a mail server says: something about this address, or about us.
///
/// `550 5.1.1` is a mailbox that does not exist, `450 4.1.2` a domain that does not. Everything else (554, a refused login,
/// a sender or a content that is not liked) would meet every other mail too.
fn judge(code: Option<u16>, why: String) -> Fate {
    let detail = why.split([' ', ':']).find_map(|word| {
        let mut parts = word.split('.').map(str::parse::<u16>);
        match (parts.next(), parts.next(), parts.next(), parts.next()) {
            (Some(Ok(4 | 5)), Some(Ok(subject)), Some(Ok(detail)), None) => Some((subject, detail)),
            _ => None,
        }
    });
    let is_address = match detail {
        // 7 and 8 are about the sender's address.
        Some((1, detail)) => !matches!(detail, 7 | 8),
        Some((2, _)) => true,
        Some(_) => false,
        None => matches!(code, Some(550..=553)),
    };
    match code {
        Some(500..) if is_address => Fate::Never(why),
        Some(_) if is_address => Fate::NotThere(why),
        _ => Fate::Later(why),
    }
}

/// A mail service with an HTTP address.
pub(crate) struct Service {
    from: From,
    url: String,
    token: Secret<String>,
    client: Option<reqwest::Client>,
}

impl Service {
    async fn send(&self, letter: &Letter) -> Fate {
        let Some(client) = &self.client else { return Fate::Later("no client".to_owned()) };
        let mut body = json!({
            "from": self.from.from.to_string(),
            "to": [letter.to],
            "subject": letter.subject,
            "text": letter.text,
            "html": letter.html,
        });
        if let Some(reply_to) = &self.from.reply_to {
            body["reply_to"] = json!(reply_to.to_string());
        }
        let ask = client
            .post(&self.url)
            .bearer_auth(self.token.expose())
            .header("idempotency-key", letter.id.to_string())
            .json(&body)
            .send();
        let answer = match ask.await {
            Ok(answer) => answer,
            Err(error) if error.is_timeout() => return Fate::Later("no answer in time".to_owned()),
            Err(_) => return Fate::Later("the mail service cannot be reached".to_owned()),
        };
        let status = answer.status();
        if status.is_success() {
            return Fate::Accepted;
        }
        let said = outgoing::read_all(answer, 4 << 10).await.unwrap_or_default();
        let why = format!("{}: {}", status.as_u16(), String::from_utf8_lossy(&said));
        // Only these two are about the mail itself. Everything else is about us or them, and may pass.
        if matches!(status.as_u16(), 400 | 422) { Fate::Never(why) } else { Fate::Later(why) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_about_one_address_is_told_from_one_about_us() {
        let judge = |code, text: &str| match judge(Some(code), text.to_owned()) {
            Fate::Never(_) => "never",
            Fate::NotThere(_) => "not there",
            Fate::Later(_) => "later",
            Fate::Accepted => "accepted",
        };
        for (code, text, fate) in [
            (550, "permanent error (550): 5.1.1 no such mailbox", "never"),
            (550, "permanent error (550): user unknown", "never"),
            (552, "permanent error (552): 5.2.2 mailbox full", "never"),
            (450, "transient error (450): 4.1.2 domain not found", "not there"),
            (452, "transient error (452): 4.2.2 mailbox full", "not there"),
            (451, "transient error (451): greylisted", "later"),
            (554, "permanent error (554): no service for 192.0.2.1", "later"),
            (550, "permanent error (550): 5.7.1 sender blocked", "later"),
            (553, "permanent error (553): 5.1.8 bad sender domain", "later"),
            (535, "permanent error (535): 5.7.8 login refused", "later"),
        ] {
            assert_eq!(judge(code, text), fate, "{text}");
        }
        assert!(matches!(super::judge(None, "connection refused".to_owned()), Fate::Later(_)));
    }
}
