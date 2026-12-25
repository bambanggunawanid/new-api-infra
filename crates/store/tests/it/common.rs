//! A database in a temporary folder with a small shop in it: two customers, two providers, a few models.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use blance_common::{
    Id, KeyId, ModelId, Ms, PriceId, ProviderId, RequestId, Secret, TestClock, UserId, Usr, random_base62,
};
use blance_money::{Ask, Micros, Usage};
use blance_shapes::{CapPeriod, Endpoint, KeyKind};
use blance_store::ledger::{
    self, AddKey, Admission, Credit, CreditFrom, Ending, KeyMoney, Refusal, Reserve, Reserved, Settle, Settled, Wallet,
};
use blance_store::{Conn, Options, Store, StoreError, Tx, new_instance, places};
use blance_vault::{Domain, Master, Masters, Purpose};
use tempfile::TempDir;

pub const RP: fn(i64) -> Micros = Micros::rupiah;
pub const DAY: Duration = Duration::from_secs(86_400);
pub const MINUTE: Duration = Duration::from_secs(60);

pub fn masters() -> Masters {
    Masters::new(Master::new(1, [1; 32]), Vec::new())
}

/// A folder in memory where there is one: these tests are about rules, not about the disk.
pub fn folder() -> TempDir {
    let memory = std::path::Path::new("/dev/shm");
    if memory.is_dir() { tempfile::tempdir_in(memory).unwrap() } else { tempfile::tempdir().unwrap() }
}

pub struct Db {
    pub store: Store,
    pub clock: TestClock,
    pub path: PathBuf,
    pub folder: Arc<TempDir>,
}

impl Db {
    /// An empty database. The clock stands at 14:00 in Jakarta on Wednesday, 23 December 2026.
    pub fn empty() -> Self {
        let folder = Arc::new(folder());
        let path = folder.path().join("blance.db");
        let clock = TestClock::default();
        let store = Store::open(&path, options(&clock)).unwrap();
        Self { store, clock, path, folder }
    }

    /// The shop: customer 1 with Rp 100.000 and a key with a cap of Rp 50.000 for ever.
    pub async fn shop() -> Self {
        let db = Self::empty();
        db.store.write(shop).await.unwrap();
        db
    }

    /// A second server on the same file, with its own memory and its own name.
    pub fn second(&self) -> Self {
        let store = Store::open(&self.path, options(&self.clock)).unwrap();
        Self { store, clock: self.clock.clone(), path: self.path.clone(), folder: self.folder.clone() }
    }

    pub async fn write<T: Send + 'static>(&self, f: impl FnOnce(&Tx) -> Result<T, StoreError> + Send + 'static) -> T {
        self.store.write(f).await.unwrap()
    }

    pub async fn read<T: Send + 'static>(&self, f: impl FnOnce(&Conn) -> Result<T, StoreError> + Send + 'static) -> T {
        self.store.read(f).await.unwrap()
    }

    /// One number or text from the database.
    pub async fn one<T: rusqlite::types::FromSql + Send + 'static>(&self, sql: &'static str) -> T {
        self.read(move |c| Ok(c.query_row(sql, (), |r| r.get(0))?)).await
    }

    pub async fn sql(&self, sql: &'static str) -> usize {
        self.write(move |tx| Ok(tx.execute(sql, ())?)).await
    }

    pub async fn wallet(&self) -> Wallet {
        self.read(|c| ledger::wallet(c, UserId(1))).await
    }

    pub async fn key(&self) -> KeyMoney {
        self.read(|c| ledger::key_money(c, KeyId(1), c.now())).await
    }

    pub async fn reserve(&self, ask: Ask) -> Admission {
        self.write(move |tx| ledger::reserve(tx, &want(ask))).await
    }

    pub async fn hold(&self, ask: Ask) -> Reserved {
        match self.reserve(ask).await {
            Admission::Reserved(reserved) => reserved,
            Admission::Refused(refusal) => panic!("refused: {refusal:?}"),
        }
    }

    pub async fn refusal(&self, ask: Ask) -> Refusal {
        match self.reserve(ask).await {
            Admission::Refused(refusal) => refusal,
            Admission::Reserved(reserved) => panic!("reserved: {reserved:?}"),
        }
    }

    pub async fn settle(&self, settle: Settle) -> Settled {
        self.write(move |tx| ledger::settle(tx, &settle)).await
    }

    /// Ends a request that used this much output at the shop's price of Rp 1 a token.
    pub async fn spend(&self, request: RequestId, rupiah: u64) -> Settled {
        self.settle(used(request, rupiah)).await
    }

    /// Reserves and settles: afterwards the key has spent so much more.
    pub async fn request(&self, rupiah: u64) -> Settled {
        let reserved = self.hold(whole(rupiah)).await;
        self.spend(reserved.request, rupiah).await
    }

    /// Every invariant holds.
    pub async fn is_sound(&self) {
        let violations = self.read(ledger::check).await;
        assert!(violations.is_empty(), "{violations:#?}");
    }
}

pub fn options(clock: &TestClock) -> Options {
    Options { masters: masters(), clock: Arc::new(clock.clone()), instance: new_instance() }
}

/// Prices of the shop's first model: Rp 1 for every token of input and output, so numbers in the tests read as rupiah.
pub const RATE: i64 = 1_000_000;
pub const MODEL: ModelId = ModelId(1);
/// Costs what the golden values of the contract use.
pub const DEAR: ModelId = ModelId(2);
/// Has long-prompt prices above 1 000 tokens.
pub const LONG: ModelId = ModelId(3);
/// Rp 652 for each request.
pub const FLAT: ModelId = ModelId(4);

pub fn shop(tx: &Tx) -> Result<(), StoreError> {
    let now = tx.now();
    for (id, name, wire) in [(1, "first", "anthropic"), (2, "second", "openai")] {
        tx.execute(
            "INSERT INTO providers (id, name, wire, base_url, state, countries, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'https://api.example.com', 'on', '[\"*\"]', ?4, ?4)",
            (id, name, wire, now),
        )?;
    }
    for (id, slug, features) in
        [(1, "plain", "[\"tools\"]"), (2, "dear", "[]"), (3, "long", "[]"), (4, "flat", "[\"gift\"]")]
    {
        tx.execute(
            "INSERT INTO models (id, slug, name, maker, context_tokens, max_output, default_output, features, sort,
                                 created_at, updated_at)
             VALUES (?1, ?2, ?2, 'maker', 1000000, 128000, 32000, ?3, ?1, ?4, ?4)",
            (id, slug, features, now),
        )?;
        tx.execute(
            "INSERT INTO routes (id, model_id, provider_id, upstream_model) VALUES (?1, ?1, 1, ?2), (?1 + 10, ?1, 2, ?2)",
            (id, slug),
        )?;
    }
    tx.execute_batch(&format!(
        "INSERT INTO prices (id, model_id, starts_at, input, output, write_5m, write_1h, read, cost, created_at, created_by)
         VALUES (1, 1, 0, {RATE}, {RATE}, {RATE}, {RATE}, {RATE}, '{{\"input\":500000,\"output\":500000}}', 0, 'test'),
                (2, 2, 0, 73704, 368520, 92130, 147408, 7370, '{{}}', 0, 'test');
         INSERT INTO prices (id, model_id, starts_at, input, output, write_5m, write_1h, read, long_over, long_input,
                             long_output, long_write_5m, long_write_1h, long_read, created_at, created_by)
         VALUES (3, 3, 0, 1000, 5000, 1250, 2000, 100, 1000, 4000, 20000, 5000, 8000, 400, 0, 'test');
         INSERT INTO prices (id, model_id, starts_at, unit, per_request, write_5m, write_1h, read, created_at, created_by)
         VALUES (4, 4, 0, 'request', 652000000, 0, 0, 0, 0, 'test');
         UPDATE models SET state = 'on';"
    ))?;
    customer(tx, "rina")?;
    add_credit(tx, UserId(1), RP(100_000))?;
    key(tx, UserId(1), RP(50_000), CapPeriod::Total)?;
    customer(tx, "budi")?;
    Ok(())
}

/// A customer with a confirmed address `<name>@example.com`.
pub fn customer(tx: &Tx, name: &str) -> Result<UserId, StoreError> {
    let id: i64 = tx.query_row("SELECT coalesce(max(id), 0) + 1 FROM users", (), |r| r.get(0))?;
    let (user, email) = (UserId(id), format!("{name}@example.com"));
    tx.execute(
        "INSERT INTO users (id, public_id, username, email_enc, email_key, email_verified_at, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
        (
            user,
            Id::<Usr>::random(),
            name,
            tx.seal(Purpose::Customer, &places::user_email(user), email.as_bytes())?,
            tx.vault().mac(Domain::Email, email.as_bytes()),
            tx.now(),
        ),
    )?;
    ledger::open_wallet(tx, user)?;
    Ok(user)
}

pub fn note(tx: &Tx, user: UserId) -> Result<i64, StoreError> {
    tx.execute("INSERT INTO notes (user_id, at, text) VALUES (?1, ?2, 'a note')", (user, tx.now()))?;
    Ok(tx.last_insert_rowid())
}

pub fn add_credit(tx: &Tx, user: UserId, amount: Micros) -> Result<(), StoreError> {
    let from = CreditFrom::Add { form: random_base62(22), note: note(tx, user)? };
    ledger::credit(tx, &Credit { user, from, amount, actor: "operator:rina".to_owned() })
        .map_err(|e| StoreError::Unreadable(e.to_string()))?;
    Ok(())
}

pub fn new_key(user: UserId, cap: Micros, period: CapPeriod) -> AddKey {
    let secret = format!("sk-blc-{}", random_base62(38));
    AddKey {
        id: Id::random(),
        user,
        kind: KeyKind::Normal,
        name: "my-app".to_owned(),
        tile: 3,
        shown_prefix: secret[..11].to_owned(),
        shown_last4: secret[41..].to_owned(),
        secret: Secret::new(secret),
        cap,
        period,
        expires_at: None,
        models: None,
        addresses: None,
        device: None,
        token: None,
        spent: Micros::ZERO,
    }
}

pub fn key(tx: &Tx, user: UserId, cap: Micros, period: CapPeriod) -> Result<KeyId, StoreError> {
    ledger::add_key(tx, &new_key(user, cap, period))
}

/// Output of so many tokens, no input: `output(500)` wants Rp 500, at least Rp 500 of them (a floor of 4 096 never cuts it).
pub fn output(rupiah: u64) -> Ask {
    Ask { input: Micros::ZERO, output_rate: RATE, asked: rupiah, floor: rupiah.min(4_096) }
}

/// The same, but all of it or nothing: longer answers are not lowered to a share of what is left.
pub fn whole(rupiah: u64) -> Ask {
    Ask { floor: rupiah, ..output(rupiah) }
}

/// A request of customer 1 with key 1 for the shop's first model.
pub fn want(ask: Ask) -> Reserve {
    Reserve {
        id: Id::random(),
        key: KeyId(1),
        model: MODEL,
        provider: ProviderId(1),
        price: PriceId(1),
        endpoint: Endpoint::Messages,
        streamed: true,
        ask,
        country: None,
        ip: Some("203.0.113.7".to_owned()),
        client: Some("test".to_owned()),
    }
}

/// The same for another model of the shop: its price has the same number.
pub fn want_model(model: ModelId, ask: Ask) -> Reserve {
    Reserve { model, price: PriceId(model.0), ..want(ask) }
}

pub fn used(request: RequestId, output: u64) -> Settle {
    Settle { usage: Usage { output, ..Usage::default() }, ..Settle::new(request, Ending::Ok) }
}

pub fn at(text: &str) -> Ms {
    Ms::parse(text).unwrap()
}

/// Waits until something is true. Only for what another thread does in real time.
pub async fn eventually(what: &str, mut check: impl AsyncFnMut() -> bool) {
    let start = std::time::Instant::now();
    while !check().await {
        assert!(start.elapsed() < Duration::from_secs(10), "waited too long: {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}
