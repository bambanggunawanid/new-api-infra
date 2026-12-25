use std::sync::Arc;
use std::time::Duration;

use blance_accounts::OpsError;
use blance_accounts::config::{Config, Testing};
use blance_accounts::operators::{By, OpsPeer};
use blance_accounts::{Accounts, OpsVisit, Role, Visit};
use blance_common::{Country, Network, Origin, Secret};
use blance_store::names::Channel;
use blance_store::outbox;
use blance_testkit::{Buyer, TestDb, authenticator_code};
use http::HeaderMap;

pub(crate) const PASSWORD: &str = "tembok hijau kereta malam";

/// The accounts on a database of their own.
pub(crate) struct Shop {
    pub db: TestDb,
    pub accounts: Arc<Accounts>,
}

/// An operator with a real session and a second factor.
#[derive(Clone)]
pub(crate) struct Boss {
    pub visit: OpsVisit,
    pub cookie: String,
    pub secret: String,
}

pub(crate) fn minutes(count: u64) -> Duration {
    Duration::from_secs(count * 60)
}

pub(crate) fn hours(count: u64) -> Duration {
    minutes(count * 60)
}

pub(crate) fn config() -> Config {
    let door = |text: &str| Origin::parse(text).unwrap();
    Config {
        breach_list: None,
        testing: Testing { may_be_local: true, roots: Vec::new() },
        ..Config::new(
            door("https://example.com"),
            door("https://api.example.com"),
            door("https://ops.example.ts.net:8443"),
        )
    }
}

pub(crate) fn secret(text: &str) -> Secret<String> {
    Secret::new(text.to_owned())
}

/// Somebody in the private network.
pub(crate) fn peer(login: &str) -> OpsPeer {
    OpsPeer {
        ip: "100.64.0.9".to_owned(),
        login: (!login.is_empty()).then(|| format!("{login}@example.com")),
        user_agent: "Browser".to_owned(),
    }
}

/// The `name=value` of a `Set-Cookie`, as the browser sends it back.
pub(crate) fn sent_back(set_cookie: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert("cookie", set_cookie.split(';').next().unwrap().parse().unwrap());
    headers
}

pub(crate) fn network(ip: &str, country: &str) -> Network {
    Network { ip: ip.parse().unwrap(), country: Country::parse(country), ..Network::local() }
}

impl Shop {
    pub fn new() -> Self {
        Self::on(TestDb::new())
    }

    pub fn on(db: TestDb) -> Self {
        let accounts = Accounts::new(db.store.clone(), config());
        Self { db, accounts }
    }

    /// A customer who has just signed in, in Indonesia.
    pub async fn buyer(&self, name: &str) -> (Buyer, Visit) {
        let buyer = self.db.customer(name).await;
        let visit = self.visit(&buyer);
        (buyer, visit)
    }

    /// The same customer after signing in again now.
    pub fn visit(&self, buyer: &Buyer) -> Visit {
        let mut visit = self.db.visit(buyer);
        visit.network = network("203.0.113.7", "ID");
        visit
    }

    /// Invites an operator, sets everything up and signs in.
    pub async fn boss(&self, name: &str, role: Role) -> Boss {
        let invitation = self.accounts.invite_operator(By::host("root"), name.to_owned(), role).await.unwrap();
        let token = invitation.link.expose().split_once("t=").unwrap().1.to_owned();
        let peer = peer(name);
        let ticket = self.accounts.accept_invite(&token, secret(PASSWORD), &peer, false).await.unwrap();
        let second = self.accounts.second_factor(&ticket).await.unwrap().secret.expose().clone();
        let code = authenticator_code(&second, self.db.store.now());
        let (signed_in, codes) = self.accounts.confirm_second_factor(&ticket, &code, &peer).await.unwrap();
        assert_eq!(codes.0.len(), 10);
        let cookie = signed_in.set_cookies[0].value().to_owned();
        let visit = self.accounts.ops_visit(&sent_back(&cookie), &peer).await.unwrap().unwrap();
        Boss { visit, cookie, secret: second }
    }

    /// The same operator after signing in again now.
    pub async fn boss_again(&self, boss: &Boss) -> Boss {
        let name = &boss.visit.operator.name;
        let ticket = super::operators::ticket(self, name).await;
        let signed_in = self.accounts.ops_sign_in_code(&ticket, &self.code(boss), &peer(name)).await.unwrap();
        let cookie = signed_in.set_cookies[0].value().to_owned();
        let visit = self.accounts.ops_visit(&sent_back(&cookie), &peer(name)).await.unwrap().unwrap();
        Boss { visit, cookie, secret: boss.secret.clone() }
    }

    /// The next code of an operator's app. A code works once, so the clock moves on.
    pub fn code(&self, boss: &Boss) -> String {
        authenticator_code(&boss.secret, self.db.later(Duration::from_secs(30)))
    }

    /// An action with a fresh code.
    pub fn with_code(&self, boss: &Boss) -> By {
        By::with_code(&boss.visit, self.code(boss))
    }

    /// The kinds of all mails and messages that wait, oldest first.
    pub async fn notices(&self) -> Vec<String> {
        self.db
            .read(|c| {
                let mut statement = c.prepare("SELECT kind FROM outbox ORDER BY id")?;
                let kinds = statement.query_map((), |r| r.get(0))?.collect::<Result<_, _>>()?;
                Ok(kinds)
            })
            .await
    }

    /// Takes the waiting mails out as the mail job does.
    pub async fn mails(&self) -> Vec<blance_shapes::Notice> {
        let taken = self.db.write(|tx| {
            let messages = outbox::take(tx, Channel::Email, 100)?;
            for message in &messages {
                outbox::done(tx, message.id)?;
            }
            Ok(messages)
        });
        taken.await.into_iter().map(|message| message.notice).collect()
    }

    /// The actions in the operators' log, oldest first; the log itself must be whole.
    pub async fn log(&self) -> Vec<String> {
        self.db
            .read(|c| {
                assert_eq!(blance_accounts::verify_audit(c, None)?.0, None, "the chain is whole");
                let mut statement = c.prepare("SELECT action FROM audit_log ORDER BY id")?;
                let actions = statement.query_map((), |r| r.get(0))?.collect::<Result<_, _>>()?;
                Ok(actions)
            })
            .await
    }

    /// Kind and target of every signal so far.
    pub async fn signals(&self) -> Vec<(String, String)> {
        self.db
            .read(|c| {
                let mut statement = c.prepare("SELECT kind, target FROM signals ORDER BY id")?;
                let signals = statement.query_map((), |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
                Ok(signals)
            })
            .await
    }
}

/// The sentence of a refusal.
pub(crate) fn says<T: std::fmt::Debug>(result: Result<T, OpsError>) -> String {
    result.unwrap_err().to_string()
}
