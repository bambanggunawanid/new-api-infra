//! Customers from their first form to their erasure, with a real database and stand-ins for mail, bot check and breach list.

mod account;
mod address;
mod closing;
mod codes;
mod export;
mod guessing;
mod log;
mod mail;
mod neutral;
mod password;
mod sessions;
mod sign_in;
mod sign_up;
mod takeover;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use blance_accounts::config::{Config, From, MailWay, SmtpServer, SmtpTls, Testing, TurnstileKeys};
use blance_accounts::people::{SignIn, SignInError, SignUp, SignedIn, Stranger};
use blance_accounts::{Accounts, SetCookie, Visit, people};
use blance_common::{Country, Network, Origin, Secret, UserId};
use blance_store::{settings, throttles};
use blance_testkit::{Buyer, MockSmtp, MockTurnstile, TestDb};
use http::{HeaderMap, header};
use serde_json::json;

pub const SITE: &str = "http://localhost:4000";
pub const PASSWORD: &str = "kopi susu gula aren";

pub const fn minutes(minutes: u64) -> Duration {
    Duration::from_secs(minutes * 60)
}

pub const fn days(days: u64) -> Duration {
    Duration::from_secs(days * 24 * 60 * 60)
}

pub fn secret(text: &str) -> Secret<String> {
    Secret::new(text.to_owned())
}

/// The service as customers meet it: open for sign-up, with a mail server.
pub struct Shop {
    pub db: TestDb,
    pub smtp: MockSmtp,
    pub accounts: Arc<Accounts>,
}

impl Shop {
    pub async fn open() -> Self {
        Self::open_with(|_| ()).await
    }

    pub async fn open_with(change: impl FnOnce(&mut Config)) -> Self {
        let (db, smtp) = (TestDb::new(), MockSmtp::start().await);
        db.write(|tx| {
            for key in ["operator.company", "operator.address", "operator.registration", "operator.privacy_contact"] {
                settings::set(tx, key, &json!("Example 1"), "ayu").unwrap();
            }
            settings::set(tx, "brand.support_email", &json!("help@example.com"), "ayu").unwrap();
            Ok(())
        })
        .await;
        let mut config = config(&smtp);
        change(&mut config);
        let accounts = Accounts::new(db.store.clone(), config);
        Self { db, smtp, accounts }
    }

    /// Another server on the same database.
    pub fn second(&self) -> Arc<Accounts> {
        Accounts::new(self.db.second().store, config(&self.smtp))
    }

    pub async fn set(&self, key: &'static str, value: serde_json::Value) {
        self.db
            .write(move |tx| {
                settings::set(tx, key, &value, "ayu").unwrap();
                Ok(())
            })
            .await;
    }

    /// A customer with the usual password.
    pub async fn customer(&self, name: &str) -> Buyer {
        let buyer = self.db.customer(name).await;
        self.give_password(buyer.user, PASSWORD).await;
        buyer
    }

    /// Sets a password without the rules, hashed with the cheapest settings so that tests stay fast.
    pub async fn give_password(&self, user: UserId, password: &str) {
        self.give_hash(user, &hash(password)).await;
    }

    pub async fn give_hash(&self, user: UserId, hash: &str) {
        let hash = hash.to_owned();
        self.db
            .write(move |tx| {
                let place = blance_store::places::user_password(user);
                let sealed = tx.seal(blance_vault::Purpose::Customer, &place, hash.as_bytes())?;
                tx.execute("UPDATE users SET password_enc = ?2 WHERE id = ?1", (user, sealed))?;
                Ok(())
            })
            .await;
    }

    /// Everything that goes on after answers is done, and all mail is out.
    pub async fn settle(&self) {
        assert!(self.accounts.finish(Duration::from_secs(10)).await);
        self.accounts.send_mail().await.unwrap();
    }

    pub async fn sign_in(&self, browser: &mut Browser, name: &str, password: &str) -> Result<SignedIn, SignInError> {
        let form = SignIn { name: name.to_owned(), password: secret(password), ..SignIn::default() };
        self.sign_in_with(browser, form).await
    }

    pub async fn sign_in_with(&self, browser: &mut Browser, form: SignIn) -> Result<SignedIn, SignInError> {
        let headers = browser.headers();
        let result = self.accounts.sign_in(form, &Stranger::read(&headers), &headers, &browser.net).await;
        if let Ok(signed_in) = &result {
            browser.take(&signed_in.set_cookies);
        }
        result
    }

    /// A browser in which this customer has just signed in.
    pub async fn browser_of(&self, name: &str) -> Browser {
        let mut browser = Browser::new("198.51.100.7");
        self.sign_in(&mut browser, name, PASSWORD).await.unwrap();
        browser
    }

    /// Opens a page that needs a session.
    pub async fn visit(&self, browser: &mut Browser) -> Visit {
        self.try_visit(browser).await.unwrap().unwrap()
    }

    pub async fn try_visit(&self, browser: &mut Browser) -> Result<Option<Visit>, blance_accounts::AuthError> {
        let result = self.accounts.visit(&browser.headers(), &browser.net).await;
        if let Ok(Some(visit)) = &result {
            browser.take(&visit.set_cookies);
        }
        result
    }

    pub async fn events(&self, user: UserId) -> Vec<String> {
        self.db
            .read(move |c| {
                let mut statement = c.prepare("SELECT kind FROM security_events WHERE user_id = ?1 ORDER BY id")?;
                let kinds = statement.query_map([user], |r| r.get(0))?;
                Ok(kinds.collect::<Result<_, _>>()?)
            })
            .await
    }

    /// How many wrong attempts are written down for a typed name: `short`, `hour` or `row`.
    pub async fn saved(&self, name: &'static str, which: &'static str) -> u32 {
        let read = move |c: &blance_store::Conn| {
            Ok(throttles::get(c, &counter(c, name, which))?.map_or(0, |throttle| throttle.fails))
        };
        self.db.read(read).await
    }
}

/// The row that counts wrong passwords for a typed name.
pub fn counter(c: &blance_store::Conn, name: &str, which: &str) -> String {
    let hash = c.vault().mac(blance_vault::Domain::TypedName, name.as_bytes());
    format!("sign_in:{}:{which}", data_encoding::HEXLOWER.encode(&hash))
}

/// The keys of a stand-in for the bot check.
pub fn keys_of(turnstile: &MockTurnstile) -> TurnstileKeys {
    TurnstileKeys {
        site_key: turnstile.site_key().to_owned(),
        secret: secret(turnstile.secret()),
        address: format!("{}/turnstile/v0/siteverify", turnstile.url()),
    }
}

pub fn config(smtp: &MockSmtp) -> Config {
    let door = |text: &str| Origin::parse(text).unwrap();
    let mut config = Config::new(door(SITE), door("https://api.example.com"), door("https://ops.example.ts.net:8443"));
    let from = From { from: "Shop <no-reply@example.com>".parse().unwrap(), reply_to: None };
    let server = SmtpServer { host: smtp.host().to_owned(), port: smtp.port(), tls: SmtpTls::Off, login: None };
    config.mail = MailWay::Smtp { from, server };
    config.answer_after = Duration::ZERO;
    config.testing = Testing { may_be_local: true, roots: Vec::new() };
    config
}

pub fn hash(password: &str) -> String {
    use argon2::password_hash::PasswordHasher as _;
    let params = argon2::Params::new(19_456, 2, 1, None).unwrap();
    let argon2 = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
    argon2.hash_password(password.as_bytes()).unwrap().to_string()
}

/// A browser: its cookies and where it is.
#[derive(Clone, Debug)]
pub struct Browser {
    pub cookies: BTreeMap<String, String>,
    pub net: Network,
}

impl Browser {
    pub fn new(ip: &str) -> Self {
        let user_agent = "Mozilla/5.0 (X11; Linux x86_64; rv:146.0) Gecko/20100101 Firefox/146.0".to_owned();
        let net = Network { ip: ip.parse().unwrap(), country: Country::parse("ID"), user_agent, ray: String::new() };
        Self { cookies: BTreeMap::new(), net }
    }

    pub fn headers(&self) -> HeaderMap {
        let mut headers = HeaderMap::new();
        let line: Vec<String> = self.cookies.iter().map(|(name, value)| format!("{name}={value}")).collect();
        if !line.is_empty() {
            headers.insert(header::COOKIE, line.join("; ").parse().unwrap());
        }
        headers.insert(header::ORIGIN, SITE.parse().unwrap());
        headers
    }

    /// Keeps cookies as a browser does.
    pub fn take(&mut self, set_cookies: &[SetCookie]) {
        for cookie in set_cookies.iter().map(SetCookie::value) {
            assert!(cookie.ends_with("; Path=/; Secure; HttpOnly; SameSite=Lax"), "{cookie}");
            let (name, value) = cookie.split(';').next().unwrap().split_once('=').unwrap();
            if cookie.contains("Max-Age=0;") {
                self.cookies.remove(name);
            } else {
                self.cookies.insert(name.to_owned(), value.to_owned());
            }
        }
    }

    /// The visitor as the server sees them, whose cookie is kept from now on.
    pub fn stranger(&mut self) -> Stranger {
        let stranger = Stranger::read(&self.headers());
        self.take(stranger.set_cookie().as_slice());
        stranger
    }
}

/// A sign-up form without mistakes.
pub fn sign_up_form(name: &str) -> SignUp {
    SignUp {
        username: name.to_owned(),
        email: format!("{name}@example.com"),
        password: secret(PASSWORD),
        country: "ID".to_owned(),
        account_kind: "person".to_owned(),
        restricted_owner: "no".to_owned(),
        accepts: true,
        check: String::new(),
    }
}
