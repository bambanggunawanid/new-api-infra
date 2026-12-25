//! A running website for a test: [`Plan`] says what is in it, [`Stage`] is the running one, [`Agent`] a visitor without a
//! browser, and [`Stage::walk`] looks at a page with a real browser in every size.
#![allow(dead_code, reason = "every test file uses its own part")]

mod agent;
mod look;
pub mod people;

use std::sync::Arc;
use std::time::Duration;

use argon2::password_hash::{PasswordHasher as _, phc::PasswordHash};
use argon2::{Algorithm, Argon2, Params, Version};
use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse as _, Response};
use axum::routing::get;
use blance_accounts::config::{Config, From, MailWay, SmtpServer, SmtpTls, Testing, TurnstileKeys};
use blance_accounts::people::{SignIn, Stranger};
use blance_accounts::{Accounts, SetCookie};
use blance_common::{Env, Network, Origin, Secret, Stop, UserId};
use blance_pay::Pay;
use blance_relay::Relay;
use blance_store::settings;
use blance_testkit::{Buyer, MockOxapay, MockSmtp, MockTripay, MockTurnstile, Sample, TestDb};
use blance_ui::{Assets, Source};
use blance_web::base::Pages;
use blance_web::{Deps, Web};
use serde_json::{Value, json};
use tokio::net::TcpListener;

pub use agent::{Agent, Ear, Got};
pub use look::press;

/// The password of every customer who can sign in.
pub const PASSWORD: &str = "kopi susu gula aren";

/// What a test wants.
#[derive(Clone, Debug)]
pub struct Plan {
    /// The account of the designs, `rina`, with two weeks of requests. Takes about two seconds.
    pub sample: bool,
    /// A mail server, and with it sign-up and reset.
    pub mail: bool,
    /// The operator's data are filled in, without which sign-up stays closed.
    pub operator: bool,
    /// The bot check.
    pub turnstile: bool,
    /// The addresses. A test can add its own to [`blance_web::pages`].
    pub pages: fn() -> Pages,
    /// Payment by bank and QRIS, and with crypto where that is allowed. Without it credit is bought by writing to us.
    pub payments: bool,
}

impl Default for Plan {
    fn default() -> Self {
        Self { sample: false, mail: true, operator: true, turnstile: false, pages: blance_web::pages, payments: true }
    }
}

/// A running website.
pub struct Stage {
    pub db: TestDb,
    pub accounts: Arc<Accounts>,
    pub web: Arc<Web>,
    pub smtp: MockSmtp,
    pub turnstile: MockTurnstile,
    pub tripay: MockTripay,
    pub oxapay: MockOxapay,
    /// Filled by [`Plan::sample`].
    pub sample: Option<Sample>,
    /// `http://localhost:<port>`
    pub url: String,
    router: Router,
    stop: Stop,
}

impl Drop for Stage {
    fn drop(&mut self) {
        self.stop.now();
    }
}

impl Stage {
    /// An empty website where everything works.
    pub async fn open() -> Self {
        Plan::default().open().await
    }

    /// The account of the designs.
    pub async fn with_sample() -> Self {
        Plan { sample: true, ..Plan::default() }.open().await
    }

    /// A customer who can sign in with [`PASSWORD`].
    pub async fn customer(&self, name: &str) -> Buyer {
        let buyer = self.db.customer(name).await;
        self.give_password(buyer.user).await;
        self.accept_terms(buyer.user).await;
        buyer
    }

    /// With it nothing is missing any more, and the console lets them in.
    pub async fn accept_terms(&self, user: UserId) {
        let sql = "UPDATE users SET terms_version = 'v1', terms_at = created_at, privacy_version = 'v1' WHERE id = ?1";
        self.db.write(move |tx| Ok(tx.execute(sql, [user])?)).await;
    }

    /// Lets a customer sign in with [`PASSWORD`].
    pub async fn give_password(&self, user: UserId) {
        let hash = cheap_hash(PASSWORD);
        self.db
            .write(move |tx| {
                let place = blance_store::places::user_password(user);
                let sealed = tx.seal(blance_vault::Purpose::Customer, &place, hash.as_bytes())?;
                tx.execute("UPDATE users SET password_enc = ?2 WHERE id = ?1", (user, sealed))?;
                Ok(())
            })
            .await;
    }

    /// Changes a setting.
    pub async fn set(&self, key: &'static str, value: Value) {
        set(&self.db, key, value).await;
    }

    /// A visitor who has never been here.
    pub fn agent(&self) -> Agent {
        Agent::new(self.router.clone(), &self.url)
    }

    /// A visitor who has signed in as this customer.
    pub async fn agent_of(&self, name: &str) -> Agent {
        let mut agent = self.agent();
        let got = agent.get(&format!("/test/in/{name}")).await;
        assert_eq!(got.status, 200, "{name} can sign in");
        agent
    }

    /// Work that goes on after answers is done, and all mail is out.
    pub async fn settle(&self) {
        assert!(self.accounts.finish(Duration::from_secs(10)).await);
        self.accounts.send_mail().await.unwrap();
    }
}

impl Plan {
    pub async fn open(self) -> Stage {
        let db = TestDb::new();
        let mut words = vec![("brand.support_email", json!("help@example.com"))];
        if self.operator {
            for name in ["company", "address", "registration", "privacy_contact"] {
                let key: &'static str = format!("operator.{name}").leak();
                words.push((key, json!("Example 1")));
            }
        }
        for (key, value) in words {
            set(&db, key, value).await;
        }
        let sample = if self.sample { Some(db.sample().await) } else { None };
        let (smtp, turnstile) = (MockSmtp::start().await, MockTurnstile::start().await);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://localhost:{}", listener.local_addr().unwrap().port());
        let door = |text: &str| Origin::parse(text).unwrap();
        let (site, api) = (door(&url), door("https://api.example.com"));

        let mut config = Config::new(site.clone(), api.clone(), door("https://ops.example.ts.net:8443"));
        config.testing = Testing { may_be_local: true, ..Testing::default() };
        config.answer_after = Duration::ZERO;
        if self.mail {
            let server = SmtpServer { host: smtp.host().into(), port: smtp.port(), tls: SmtpTls::Off, login: None };
            let from = From { from: "Shop <no-reply@example.com>".parse().unwrap(), reply_to: None };
            config.mail = MailWay::Smtp { from, server };
        }
        config.turnstile = self.turnstile.then(|| TurnstileKeys {
            site_key: turnstile.site_key().to_owned(),
            secret: Secret::new(turnstile.secret().to_owned()),
            address: format!("{}/turnstile/v0/siteverify", turnstile.url()),
        });
        let accounts = Accounts::new(db.store.clone(), config);

        let stop = Stop::new();
        let (tripay, oxapay) = (MockTripay::start().await, MockOxapay::start().await);
        tripay.use_clock(Arc::new(db.clock.clone()));
        oxapay.use_clock(Arc::new(db.clock.clone()));
        let tills = json!({ "tripay": tripay.base_url(), "oxapay": oxapay.base_url() }).to_string();
        let mut env = vec![("SITE_URL", url.as_str())];
        if self.payments {
            env.extend([
                ("PAY_PROVIDER", "tripay"),
                ("TRIPAY_MODE", "sandbox"),
                ("TRIPAY_MERCHANT_CODE", tripay.merchant_code()),
                ("TRIPAY_API_KEY", tripay.api_key()),
                ("TRIPAY_PRIVATE_KEY", tripay.private_key()),
                ("CRYPTO_ENABLED", "true"),
                ("OXAPAY_MERCHANT_KEY", oxapay.merchant_key()),
                ("PAY_TEST_BASE_URLS", &tills),
            ]);
        }
        let config = blance_pay::Config::from_env(&Env::from_pairs(env)).unwrap_or_else(|p| panic!("{p:?}"));
        let pay = Pay::new(blance_pay::Deps { store: db.store.clone(), config, stop: stop.clone() }).unwrap();
        let relay = Relay::new(blance_relay::Config::default().trusting_this_machine(), db.store.clone()).unwrap();
        let assets = Arc::new(Assets::new(blance_web::STATIC, Source::Disk));
        let web = Web::new(Deps {
            store: db.store.clone(),
            accounts: Arc::clone(&accounts),
            pay: Arc::clone(&pay),
            relay,
            assets: Arc::clone(&assets),
            config: blance_web::Config { site, api },
        });
        let own = Router::new()
            .route("/test/in/{name}", get(sign_in))
            .with_state(Arc::clone(&accounts))
            .route("/assets/{name}", get(move |Path(name): Path<String>| async move { asset(&assets, &name) }))
            // Browsers ask for it by themselves.
            .route("/favicon.svg", get(|| async { StatusCode::NO_CONTENT }));
        let pages = (self.pages)();
        let own = own.merge(blance_pay::routes(pay));
        let router = pages.into_router(Arc::clone(&web)).merge(own).layer(axum::middleware::from_fn(edge));
        let (serving, end) = (router.clone(), stop.clone());
        stop.spawn(async move {
            let stopped = async move { end.stopping().await };
            axum::serve(listener, serving).with_graceful_shutdown(stopped).await.unwrap();
        });
        let stage = Stage { db, accounts, web, smtp, turnstile, tripay, oxapay, sample, url, router, stop };
        if let Some(sample) = &stage.sample {
            stage.give_password(sample.rina.user).await;
            stage.accept_terms(sample.rina.user).await;
        }
        stage
    }
}

/// What the edge and the server do before a page: they say where a request comes from.
async fn edge(mut request: Request, next: Next) -> Response {
    let network = network(request.headers());
    request.extensions_mut().insert(network);
    next.run(request).await
}

fn network(headers: &HeaderMap) -> Network {
    let text = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
    Network {
        ip: text("x-real-ip").and_then(|ip| ip.parse().ok()).unwrap_or(std::net::IpAddr::from([203, 0, 113, 7])),
        country: blance_common::Country::parse(text("cf-ipcountry").unwrap_or("ID")),
        user_agent: text("user-agent").unwrap_or_default().to_owned(),
        ..Network::local()
    }
}

/// Signs somebody in without the page for it.
async fn sign_in(State(accounts): State<Arc<Accounts>>, Path(name): Path<String>, headers: HeaderMap) -> Response {
    let form = SignIn { name, password: Secret::new(PASSWORD.to_owned()), ..SignIn::default() };
    let signed_in = accounts.sign_in(form, &Stranger::read(&headers), &headers, &Network::local()).await;
    // A browser goes nowhere for an answer without content.
    let mut response = "in".into_response();
    SetCookie::put(&signed_in.unwrap().set_cookies, response.headers_mut());
    response
}

fn asset(assets: &Assets, name: &str) -> Response {
    let Some((asset, _)) = assets.find(&format!("/assets/{name}")) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    ([(header::CONTENT_TYPE, asset.content_type)], asset.body.to_vec()).into_response()
}

async fn set(db: &TestDb, key: &'static str, value: Value) {
    db.write(move |tx| {
        settings::set(tx, key, &value, "ayu").unwrap();
        Ok(())
    })
    .await;
}

/// The cheapest settings that count, so that tests stay fast.
fn cheap_hash(password: &str) -> String {
    let hasher = Argon2::new(Algorithm::Argon2id, Version::V0x13, Params::new(8, 1, 1, None).unwrap());
    let hash: PasswordHash = hasher.hash_password_with_salt(password.as_bytes(), b"a salt for tests").unwrap();
    hash.to_string()
}
