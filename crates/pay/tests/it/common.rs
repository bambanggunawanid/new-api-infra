use std::ops::Deref;
use std::sync::Arc;
use std::time::Duration;

use blance_common::{Country, Env, Network, OrderId, Stop};
use blance_pay::{Config, Deps, NewOrder, Order, Pay, PayError, routes};
use blance_shapes::{Code, Notice};
use blance_store::names::{Channel, PayMethod};
use blance_store::{outbox, settings};
use blance_testkit::pay::{Callback, Reply, Till};
use blance_testkit::{Buyer, MockDuitku, MockOxapay, MockTripay, Server, TestDb, serve};
use serde_json::{Value, json};

pub const MINUTE: Duration = Duration::from_secs(60);
pub const HOUR: Duration = Duration::from_secs(3_600);

/// The three stand-ins. Two servers of one test share them.
pub struct Tills {
    pub tripay: MockTripay,
    pub duitku: MockDuitku,
    pub oxapay: MockOxapay,
}

/// A server that takes payments.
pub struct Shop {
    pub db: TestDb,
    pub pay: Arc<Pay>,
    pub tills: Arc<Tills>,
    pub stop: Stop,
    web: Server,
    settings: Vec<(String, String)>,
}

impl Deref for Shop {
    type Target = TestDb;
    fn deref(&self) -> &TestDb {
        &self.db
    }
}

/// Waits until something is so.
pub async fn until(is: impl Fn() -> bool) {
    blance_testkit::eventually(Duration::from_secs(10), || async { is() }).await;
}

impl Shop {
    /// Nothing that was begun behind an answer is still going on.
    pub fn pay_is_idle(&self) -> bool {
        self.stop.running() == 0
    }

    /// Tripay takes new payments, OxaPay too, and Duitku is connected.
    pub async fn new() -> Self {
        Self::with(&[]).await
    }

    /// With other settings; an empty value takes a setting away.
    pub async fn with(changes: &[(&str, &str)]) -> Self {
        let db = TestDb::new();
        let tills = Arc::new(Tills {
            tripay: MockTripay::start().await,
            duitku: MockDuitku::start().await,
            oxapay: MockOxapay::start().await,
        });
        for till in [&*tills.tripay as &Till, &tills.duitku, &tills.oxapay] {
            till.use_clock(Arc::new(db.clock.clone()));
        }
        let bases = json!({
            "tripay": tills.tripay.base_url(), "duitku": tills.duitku.base_url(), "oxapay": tills.oxapay.base_url(),
        });
        let mut settings: Vec<(String, String)> = [
            ("SITE_URL", "https://example.com"),
            ("PAY_PROVIDER", "tripay"),
            ("TRIPAY_MERCHANT_CODE", tills.tripay.merchant_code()),
            ("TRIPAY_API_KEY", tills.tripay.api_key()),
            ("TRIPAY_PRIVATE_KEY", tills.tripay.private_key()),
            ("DUITKU_MERCHANT_CODE", tills.duitku.merchant_code()),
            ("DUITKU_API_KEY", tills.duitku.api_key()),
            ("CRYPTO_ENABLED", "true"),
            ("OXAPAY_MERCHANT_KEY", tills.oxapay.merchant_key()),
            ("PAY_TEST_BASE_URLS", &bases.to_string()),
        ]
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .to_vec();
        change(&mut settings, changes);
        Self::open(db, tills, settings).await
    }

    async fn open(db: TestDb, tills: Arc<Tills>, settings: Vec<(String, String)>) -> Self {
        let config = Config::from_env(&Env::from_pairs(settings.clone())).unwrap_or_else(|p| panic!("{p:?}"));
        let stop = Stop::new();
        let pay = Pay::new(Deps { store: db.store.clone(), config, stop: stop.clone() }).unwrap();
        let web = serve(routes(Arc::clone(&pay))).await;
        Self { db, pay, tills, stop, web, settings }
    }

    /// Another server on the same database, as during a deploy.
    pub async fn second(&self) -> Self {
        self.second_with(&[]).await
    }

    pub async fn second_with(&self, changes: &[(&str, &str)]) -> Self {
        let mut settings = self.settings.clone();
        change(&mut settings, changes);
        Self::open(self.db.second(), Arc::clone(&self.tills), settings).await
    }

    pub async fn start(&self, buyer: &Buyer, new: NewOrder) -> Result<Order, PayError> {
        self.pay.start(&buyer.customer, new, &indonesia()).await
    }

    /// An order for Rp 100.000 by QRIS that waits for its money.
    pub async fn waiting(&self, buyer: &Buyer) -> OrderId {
        self.start(buyer, bank(100_000)).await.unwrap().id
    }

    /// A crypto order for Rp 100.000 from Singapore.
    pub async fn waiting_crypto(&self, buyer: &Buyer) -> OrderId {
        self.pay.start(&buyer.customer, crypto(100_000), &from("SG")).await.unwrap().id
    }

    /// Sends a callback to this server.
    pub async fn notify(&self, callback: Callback, provider: &str) -> Reply {
        callback.to(&self.webhook(provider)).send().await
    }

    pub fn webhook(&self, provider: &str) -> String {
        format!("{}/api/pay/webhook/{provider}", self.web.url())
    }

    /// The customer pays, and Tripay reports it.
    pub async fn paid(&self, id: OrderId) -> Reply {
        self.tills.tripay.pay(id.as_str());
        self.notify(self.tills.tripay.callback(id.as_str()), "tripay").await
    }

    /// 25 hours with a round of the job every half an hour.
    pub async fn a_day_of_polls(&self) {
        for _ in 0..50 {
            self.later(30 * MINUTE);
            self.pay.poll_due().await;
        }
    }

    pub async fn state(&self, id: OrderId) -> String {
        self.db.one(format!("SELECT state FROM orders WHERE id = '{id}'")).await
    }

    pub async fn text(&self, id: OrderId, column: &str) -> String {
        self.db.one(format!("SELECT coalesce({column}, '') FROM orders WHERE id = '{id}'")).await
    }

    /// Whole rupiah.
    pub async fn balance(&self, buyer: &Buyer) -> i64 {
        self.db.one(format!("SELECT balance / 1000000 FROM wallets WHERE user_id = {}", buyer.user.0)).await
    }

    pub async fn count(&self, table: &str) -> i64 {
        self.db.one(format!("SELECT count(*) FROM {table}")).await
    }

    /// The states that an order went through.
    pub async fn trail(&self, id: OrderId) -> Vec<String> {
        self.db
            .read(move |c| {
                let mut statement = c.prepare(
                    "SELECT to_state FROM order_events WHERE order_id = ?1 AND to_state IS NOT NULL ORDER BY id",
                )?;
                Ok(statement.query_map([id], |r| r.get(0))?.collect::<Result<_, _>>()?)
            })
            .await
    }

    pub async fn set(&self, key: &'static str, value: Value) {
        self.db.write(move |tx| Ok(settings::set(tx, key, &value, "test"))).await.unwrap();
    }

    /// Everything that waits to be sent, as notices.
    pub async fn notices(&self) -> Vec<Notice> {
        self.db
            .write(|tx| {
                let mut all = Vec::new();
                for channel in [Channel::Email, Channel::TelegramOps] {
                    for message in outbox::take(tx, channel, 500)? {
                        outbox::done(tx, message.id)?;
                        all.push(message.notice);
                    }
                }
                Ok(all)
            })
            .await
    }

    /// The kinds of what waits to be sent.
    pub async fn told(&self) -> Vec<&'static str> {
        self.notices().await.iter().map(|n| n.kind().as_str()).collect()
    }

    /// The hash of the ledger's rules holds, and nothing is credited twice.
    pub async fn is_sound(&self) {
        self.db.is_sound().await;
        let twice =
            "SELECT count(*) FROM (SELECT ref FROM ledger WHERE kind = 'topup' GROUP BY ref HAVING count(*) > 1)";
        assert_eq!(self.db.one::<i64>(twice).await, 0);
    }
}

fn change(settings: &mut Vec<(String, String)>, changes: &[(&str, &str)]) {
    for (name, value) in changes {
        settings.retain(|s| s.0 != *name);
        if !value.is_empty() {
            settings.push(((*name).to_owned(), (*value).to_owned()));
        }
    }
}

pub fn form() -> String {
    blance_common::random_base62(22)
}

/// The same as a text that lives as long as the test, for closures that only borrow it.
pub fn new_form() -> &'static str {
    Box::leak(form().into_boxed_str())
}

/// QRIS for this amount, with a form of its own.
pub fn bank(rupiah: i64) -> NewOrder {
    NewOrder {
        method: PayMethod::Bank,
        rupiah,
        channel: Some("QRIS2".to_owned()),
        email: None,
        phone: None,
        accepts_notice: false,
        form: form(),
    }
}

pub fn crypto(rupiah: i64) -> NewOrder {
    NewOrder { method: PayMethod::Crypto, channel: None, accepts_notice: true, ..bank(rupiah) }
}

pub fn from(country: &str) -> Network {
    Network { country: Country::parse(country), ..Network::local() }
}

pub fn indonesia() -> Network {
    from("ID")
}

#[track_caller]
pub fn code<T: std::fmt::Debug>(result: Result<T, PayError>) -> Code {
    result.unwrap_err().code()
}
