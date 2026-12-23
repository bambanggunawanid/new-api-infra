//! A mail server.

mod mail;
mod talk;

pub use mail::Mail;

use std::fmt;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use blance_common::Stop;
use tokio::net::TcpListener;
use tokio::sync::watch;

use crate::net::{Gate, PATIENCE, TestCa, lock};

const USER: &str = "mailer@example.test";
const PASSWORD: &str = "mock-smtp-password";

/// Older mails are forgotten beyond this number.
const MOST_MAILS: usize = 10_000;

/// Whether the connection is encrypted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SmtpTls {
    /// Plain text.
    #[default]
    Off,
    /// Plain text until `STARTTLS`; login and mail only after it.
    StartTls,
    /// TLS from the first byte.
    Implicit,
}

/// A point in the conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SmtpStage {
    /// The greeting.
    Connect,
    /// `AUTH`
    Login,
    /// `MAIL FROM`
    Sender,
    /// `RCPT TO`
    Recipient,
    /// `DATA`
    Data,
    /// The answer after the whole mail.
    Content,
}

/// What goes wrong there.
#[derive(Clone, Debug)]
pub enum SmtpTrouble {
    /// Refuses with this code and text. 4xx: try again later. 5xx: never.
    Refuse(u16, String),
    /// Goes on after this time.
    Slow(Duration),
    /// Goes on when the test opens the gate.
    Hold(Gate),
    /// Closes the connection.
    BreakOff,
    /// Only after the whole mail: keeps it and closes the connection without saying so.
    LoseAnswer,
}

struct State {
    tls: SmtpTls,
    needs_login: bool,
    mails: Mutex<Vec<Mail>>,
    count: watch::Sender<usize>,
    /// Stage, trouble, and whether it stays.
    troubles: Mutex<Vec<(SmtpStage, SmtpTrouble, bool)>>,
}

impl State {
    fn take(&self, stage: SmtpStage) -> Option<SmtpTrouble> {
        let mut troubles = lock(&self.troubles);
        let at = troubles.iter().position(|(place, _, _)| *place == stage)?;
        if troubles[at].2 { Some(troubles[at].1.clone()) } else { Some(troubles.remove(at).1) }
    }

    fn keep(&self, mail: Mail) {
        let mut mails = lock(&self.mails);
        if mails.len() >= MOST_MAILS {
            mails.remove(0);
        }
        mails.push(mail);
        drop(mails);
        self.count.send_modify(|n| *n += 1);
    }
}

/// A mail server on a free port of 127.0.0.1 that keeps every mail. It stops when it is dropped.
pub struct MockSmtp {
    addr: SocketAddr,
    state: Arc<State>,
    stop: Stop,
}

impl fmt::Debug for MockSmtp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MockSmtp({})", self.addr)
    }
}

impl MockSmtp {
    /// Without encryption. A login is not needed, but a wrong one is refused.
    pub async fn start() -> Self {
        Self::start_with(SmtpTls::Off, false).await
    }

    /// With encryption, and with `needs_login` refusing mails before a login. The certificate is for `localhost`,
    /// signed by [`TestCa::shared`].
    pub async fn start_with(tls: SmtpTls, needs_login: bool) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.expect("a free port of 127.0.0.1");
        let addr = listener.local_addr().expect("a bound socket has an address");
        let state = Arc::new(State {
            tls,
            needs_login,
            mails: Mutex::default(),
            count: watch::Sender::new(0),
            troubles: Mutex::default(),
        });
        let stop = Stop::new();
        let (own, tasks) = (Arc::clone(&state), stop.clone());
        let acceptor = (tls != SmtpTls::Off).then(|| TestCa::shared().acceptor(&[]));
        stop.spawn(async move {
            loop {
                let Ok((socket, _)) = listener.accept().await else {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    continue;
                };
                let (state, acceptor) = (Arc::clone(&own), acceptor.clone());
                // A client that goes away is part of many tests.
                tasks.spawn(async move { drop(talk::serve(&state, socket, acceptor).await) });
            }
        });
        Self { addr, state, stop }
    }

    /// `SMTP_HOST`. With TLS it is the name in the certificate.
    pub fn host(&self) -> &'static str {
        if self.state.tls == SmtpTls::Off { "127.0.0.1" } else { "localhost" }
    }

    /// `SMTP_PORT`
    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    /// `SMTP_USER`
    pub fn user(&self) -> &'static str {
        USER
    }

    /// `SMTP_PASSWORD`
    pub fn password(&self) -> &'static str {
        PASSWORD
    }

    /// Every mail it has taken, oldest first.
    pub fn mails(&self) -> Vec<Mail> {
        lock(&self.state.mails).clone()
    }

    /// The mails to one address.
    pub fn mails_to(&self, address: &str) -> Vec<Mail> {
        self.mails().into_iter().filter(|mail| mail.to.iter().any(|to| to == address)).collect()
    }

    /// Waits for the n-th mail to an address (counted from 1).
    pub async fn wait_for(&self, address: &str, number: usize) -> Mail {
        let mut count = self.state.count.subscribe();
        let look = async {
            loop {
                count.borrow_and_update();
                if let Some(mail) = self.mails_to(address).into_iter().nth(number.max(1) - 1) {
                    return mail;
                }
                // The sender lives in `self`, so this cannot fail.
                let _ = count.changed().await;
            }
        };
        match tokio::time::timeout(PATIENCE, look).await {
            Ok(mail) => mail,
            Err(_) => panic!("no mail {number} to {address} within {PATIENCE:?}; there are {:?}", self.mails()),
        }
    }

    /// The next conversation that reaches this stage meets this trouble.
    pub fn trouble(&self, stage: SmtpStage, trouble: SmtpTrouble) {
        lock(&self.state.troubles).push((stage, trouble, false));
    }

    /// Every conversation meets it until [`MockSmtp::heal`].
    pub fn always(&self, stage: SmtpStage, trouble: SmtpTrouble) {
        lock(&self.state.troubles).push((stage, trouble, true));
    }

    /// Forgets all troubles.
    pub fn heal(&self) {
        lock(&self.state.troubles).clear();
    }
}

impl Drop for MockSmtp {
    fn drop(&mut self) {
        self.stop.now();
    }
}
