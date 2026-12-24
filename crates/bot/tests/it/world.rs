use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;

use blance_accounts::config::{Config as AccountsConfig, Testing};
use blance_accounts::{Accounts, Visit};
use blance_api::{Api, Deps, Pace};
use blance_bot::{Config, Times};
use blance_common::{Clock as _, Country, Env, Id, Network, Origin, Secret, Stop, Tgl};
use blance_money::Micros;
use blance_relay::Relay;
use blance_shapes::{CapPeriod, LinkClaim, Notice};
use blance_store::outbox::{self, To};
use blance_store::settings;
use blance_testkit::{
    Buyer, MockModel, MockTelegram, Server, TelegramBot, TestCa, TestDb, TestKey, TestModel, eventually, serve,
};
use serde_json::Value;

use crate::listener::{Listener, TOKEN};

pub const RP: fn(i64) -> Micros = Micros::rupiah;
/// The person in Telegram.
pub const ME: i64 = 77;
pub const GROUP: i64 = -1_001;
pub const SOON: Duration = Duration::from_secs(8);

/// Everything the bots talk to, and somebody who uses them.
pub struct World {
    pub db: TestDb,
    pub accounts: Arc<Accounts>,
    pub maker: MockModel,
    pub telegram: MockTelegram,
    pub buyer: Buyer,
    pub key: TestKey,
    pub model: TestModel,
    /// Two servers, the first one active.
    pub servers: Vec<(Arc<Listener>, Server)>,
    pub stop: Stop,
}

pub fn quick() -> Times {
    let ms = Duration::from_millis;
    Times {
        person: ms(1),
        group: ms(1),
        draft: ms(10),
        allow: ms(20),
        merge: ms(400),
        hello: Duration::from_secs(600),
        pause: ms(20),
        // The server waits half a second for the last numbers of an answer that nobody takes any more.
        cost: ms(300),
        next_piece: ms(100),
        last_answers: ms(150),
    }
}

/// Everything that any test in this process has logged.
static LOG: Mutex<Vec<u8>> = Mutex::new(Vec::new());

struct Keep;

impl Write for Keep {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        LOG.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub fn log() -> String {
    String::from_utf8_lossy(&LOG.lock().unwrap()).into_owned()
}

fn keep_the_log() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let filter = tracing_subscriber::EnvFilter::new("debug,blance_bot=trace,blance_client=trace");
        let _ = tracing_subscriber::fmt().with_env_filter(filter).with_ansi(false).with_writer(|| Keep).try_init();
    });
}

/// A database with one customer, a key and a model where a token costs Rp 1.
async fn shop(credit: i64) -> (TestDb, MockModel, TestModel, Buyer, TestKey) {
    let (db, maker) = (TestDb::new(), MockModel::start().await);
    let (url, secret) = (maker.url(), maker.key().to_owned());
    let provider = db
        .provider_with("Maker One", |new| {
            (new.wire, new.preset, new.base_url, new.secret) = ("anthropic", "custom".to_owned(), url, secret);
        })
        .await;
    let model = db.model("m-1", provider).await;
    let buyer = db.customer_with("ann", |new| new.credit = RP(credit)).await;
    let key = db
        .key_with(&buyer, |key| {
            key.name = "Production".to_owned();
            key.cap = RP(100_000);
        })
        .await;
    (db, maker, model, buyer, key)
}

fn door_config() -> blance_api::Config {
    blance_api::Config {
        site: Origin::parse("https://example.com").unwrap(),
        ops: Origin::parse("https://ops.example.ts.net:8443").unwrap(),
        bot_token: Some(Secret::new(TOKEN.to_owned())),
        pace: Pace { look: Duration::from_millis(5), ..Pace::default() },
    }
}

impl World {
    /// Bots that have said hello, without chat.
    pub async fn open() -> Self {
        Self::with(false, quick()).await
    }

    /// The same with `BOT_CHAT=on`.
    pub async fn chatting() -> Self {
        Self::with(true, quick()).await
    }

    pub async fn with(chat: bool, times: Times) -> Self {
        let (db, maker, model, buyer, key) = shop(1_000_000).await;
        Self::on(db, maker, model, buyer, key, chat, times).await
    }

    /// The same for somebody with so many rupiah.
    pub async fn with_credit(chat: bool, rupiah: i64) -> Self {
        let (db, maker, model, buyer, key) = shop(rupiah).await;
        Self::on(db, maker, model, buyer, key, chat, quick()).await
    }

    pub async fn on(
        db: TestDb,
        maker: MockModel,
        model: TestModel,
        buyer: Buyer,
        key: TestKey,
        chat: bool,
        times: Times,
    ) -> Self {
        keep_the_log();
        let door = |text: &str| Origin::parse(text).unwrap();
        let config = AccountsConfig {
            breach_list: None,
            testing: Testing { may_be_local: true, roots: Vec::new() },
            ..AccountsConfig::new(
                door("https://example.com"),
                door("https://api.example.com"),
                door("https://ops.example.ts.net:8443"),
            )
        };
        let accounts = Accounts::new(db.store.clone(), config);
        let (clock, start) = (db.clock.clone(), db.clock.now());
        let config = blance_relay::Config::default()
            .trusting_this_machine()
            .with_roots(TestCa::shared().roots())
            .with_skew(move || clock.now().since(start));
        let relay = Relay::new(config, db.store.clone()).unwrap();
        relay.start().await.unwrap();
        db.store.take_active().await.unwrap();
        let support = serde_json::json!("support@example.com");
        db.write(move |tx| {
            settings::set(tx, "brand.support_email", &support, "ana").unwrap();
            Ok(())
        })
        .await;
        let mut servers = Vec::new();
        for is_active in [true, false] {
            let listener = Arc::new(Listener {
                api: Api::new(Deps {
                    store: db.store.clone(),
                    accounts: accounts.clone(),
                    relay: relay.clone(),
                    config: door_config(),
                }),
                active: AtomicBool::new(is_active),
                lost_acks: AtomicUsize::new(0),
            });
            servers.push((listener.clone(), serve(listener.routes()).await));
        }
        let telegram = MockTelegram::start().await;
        telegram.ops().knows(GROUP);
        let world = Self { db, accounts, maker, telegram, buyer, key, model, servers, stop: Stop::new() };
        world.start(&world.stop, chat, times);
        world.telegram.wait_for("setMyShortDescription", 2).await;
        world.telegram.ops().wait_for("deleteMyCommands", 1).await;
        world
    }

    pub fn settings(&self, chat: bool) -> Vec<(&'static str, String)> {
        vec![
            ("BOT_SERVICE_TOKEN", TOKEN.to_owned()),
            ("TG_BOT_TOKEN", self.telegram.token().to_owned()),
            ("TG_OPS_BOT_TOKEN", self.telegram.ops().token().to_owned()),
            ("TG_OPS_CHAT_ID", GROUP.to_string()),
            ("BOT_CHAT", chat.to_string()),
        ]
    }

    pub fn addresses(&self) -> String {
        self.servers.iter().map(|(_, server)| server.url()).collect::<Vec<_>>().join(",")
    }

    pub fn start(&self, stop: &Stop, chat: bool, times: Times) {
        let env = Env::from_pairs(self.settings(chat));
        let config = Config::from_env(&env, Some(&self.addresses())).unwrap();
        let config = config.with_telegram(&self.telegram.url()).with_times(times);
        blance_bot::start(&config, Arc::new(self.db.clock.clone()), stop).unwrap();
    }

    /// The customer, signed in on the website a moment ago.
    pub fn visit(&self) -> Visit {
        self.visit_of(&self.buyer)
    }

    pub fn visit_of(&self, buyer: &Buyer) -> Visit {
        let mut visit = self.db.visit(buyer);
        visit.network = Network { country: Country::parse("ID"), ..Network::local() };
        visit
    }

    /// The website offers a link; this is its code.
    pub async fn offer(&self) -> (Id<Tgl>, String) {
        let offer = self.accounts.offer_telegram(&self.visit(), RP(25_000), CapPeriod::Month).await.unwrap();
        (offer.id, offer.address.0.split_once("?start=").unwrap().1.to_owned())
    }

    /// Goes through all steps of the server's side, as if it had happened long ago.
    pub async fn link_in(&self, person: i64, language: &str) -> Id<Tgl> {
        let (id, code) = self.offer().await;
        let (name, username, language) = ("Rina".to_owned(), Some("rina".to_owned()), language.to_owned());
        let claim = LinkClaim { code, telegram_user_id: person, name, username, language };
        self.accounts.claim_telegram(claim).await.unwrap();
        self.accounts.allow_telegram(&self.visit(), id).await.unwrap();
        self.telegram.knows(person);
        id
    }

    /// The person of the tests, reading English.
    pub async fn link(&self) -> Id<Tgl> {
        self.link_in(ME, "en").await
    }

    /// Links and chooses the model.
    pub async fn link_and_choose(&self) {
        self.link().await;
        self.db.sql("UPDATE telegram_links SET model = 'm-1'").await;
    }

    pub fn say(&self, text: &str) {
        self.telegram.user_says_in(ME, "en", text);
    }

    /// Writes, and waits for an answer with these words.
    pub async fn ask(&self, text: &str, answer: &str) -> Value {
        self.say(text);
        self.hears(answer).await
    }

    /// Waits until the person sees a message with these words, and gives it.
    pub async fn hears(&self, words: &str) -> Value {
        sees(&self.telegram, ME, words).await
    }

    /// The same when the bot waits first, because Telegram asked for that or was away.
    pub async fn hears_after_a_while(&self, words: &str) -> Value {
        for _ in 0..200 {
            if self.texts().iter().any(|text| text.contains(words)) {
                break;
            }
            // Real answers of the stand-ins come in between.
            tokio::time::sleep(Duration::from_millis(10)).await;
            pass(Duration::from_secs(2)).await;
        }
        self.hears(words).await
    }

    /// Presses the button whose words begin like this, on a message with it.
    pub fn press(&self, message: &Value, words: &str) {
        let id = message["message_id"].as_i64().unwrap();
        self.telegram.user_presses(ME, id, &button(message, words));
    }

    /// Every text that the person sees now.
    pub fn texts(&self) -> Vec<String> {
        texts(&self.telegram, ME)
    }

    /// The customer deletes the bot's key on the website.
    pub async fn delete_the_bots_key(&self) {
        let sql = "SELECT id FROM api_keys WHERE kind = 'telegram' AND state <> 'deleted'";
        let key = blance_common::KeyId(self.db.one::<i64>(sql).await);
        let by = blance_store::names::StateBy::Customer;
        self.db.write(move |tx| blance_store::ledger::close_key(tx, key, by, None)).await;
    }

    pub async fn notify(&self, notice: Notice, dedupe: &'static str) {
        let user = self.buyer.user;
        self.db.write(move |tx| outbox::push(tx, To::Customer(user), &notice, dedupe)).await;
    }

    pub async fn alert(&self, notice: Notice, dedupe: String) {
        self.db.write(move |tx| outbox::push(tx, To::Operators, &notice, &dedupe)).await;
    }

    /// Waits until this many rows of the outbox are in this state.
    pub async fn outbox(&self, channel: &str, state: &str, count: i64) {
        let sql = format!("SELECT count(*) FROM outbox WHERE channel = '{channel}' AND state = '{state}'");
        eventually(SOON, async || self.db.one::<i64>(sql.clone()).await == count).await;
    }

    /// Ends the bots and looks at everything they have said and logged.
    pub async fn end(self) {
        self.stop.now();
        assert!(self.stop.wait(SOON).await, "{} tasks go on", self.stop.running());
        nothing_leads_to_a_payment(&self.telegram);
        nothing_is_given_away(&[self.telegram.token(), self.telegram.ops().token(), TOKEN]);
        self.db.is_sound().await;
    }
}

/// Lets the time of the bot go on. The clock of the database stays.
pub async fn pass(time: Duration) {
    tokio::time::pause();
    tokio::time::advance(time).await;
    tokio::time::resume();
}

/// Time in which something would happen that must not happen.
pub async fn a_moment() {
    tokio::time::sleep(Duration::from_millis(300)).await;
}

pub fn count(all: &[String], words: &str) -> usize {
    all.iter().filter(|text| text.contains(words)).count()
}

pub fn texts(bot: &TelegramBot, chat: i64) -> Vec<String> {
    let text =
        |message: &Value| message["text"].as_str().or(message["caption"].as_str()).unwrap_or_default().to_owned();
    bot.chat(chat).iter().map(text).collect()
}

pub async fn sees(bot: &TelegramBot, chat: i64, words: &str) -> Value {
    let end = tokio::time::Instant::now() + SOON;
    loop {
        let found = bot.chat(chat).into_iter().rev().find(|message| {
            [&message["text"], &message["caption"]].iter().any(|text| text.as_str().is_some_and(|t| t.contains(words)))
        });
        if let Some(found) = found {
            return found;
        }
        assert!(tokio::time::Instant::now() < end, "nobody said {words:?}, but {:#?}", texts(bot, chat));
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// What a button sends when it is pressed.
pub fn button(message: &Value, words: &str) -> String {
    let rows = message["reply_markup"]["inline_keyboard"].as_array().unwrap_or_else(|| panic!("no buttons: {message}"));
    let all = rows.iter().filter_map(Value::as_array).flatten();
    let found = all.clone().find(|button| button["text"].as_str().unwrap().starts_with(words));
    let found = found.unwrap_or_else(|| panic!("no button {words:?}: {message}"));
    found["callback_data"].as_str().unwrap().to_owned()
}

/// E39: nothing that the customers' bot ever sends is a way to pay, or leads to one. Only a model's own words may hold
/// addresses, and the tests let it say `example.org`.
fn nothing_leads_to_a_payment(bot: &TelegramBot) {
    for call in bot.all_calls().into_iter().filter(|call| call.method != "getUpdates") {
        let body = call.body.to_string();
        assert!(!call.body["reply_markup"].to_string().contains("url"), "a button opens an address: {body}");
        let said = body.replace("https://example.org", "").to_lowercase();
        for forbidden in
            ["http", "t.me/", "/app/", "add credit", "top up", "isi saldo", "tambah kredit", "qris", "web_app"]
        {
            assert!(!said.contains(forbidden), "{} says {forbidden}: {body}", call.method);
        }
    }
}

/// No token and nothing that people wrote is in the log or in an error.
fn nothing_is_given_away(secrets: &[&str]) {
    let log = log();
    assert!(log.contains("blance_bot"), "the log is not kept");
    for secret in secrets.iter().copied().chain(["hunter2", "Rina", "ann@example.com"]) {
        let found = log.lines().find(|line| line.contains(secret));
        assert!(found.is_none(), "the log has {secret}: {found:?}");
    }
}
