//! Customers, keys, models and so on, made the way the service makes them: money only through the ledger. Each has
//! sensible values already; the `_with` functions change what a test is about.

use std::time::Duration;

use blance_accounts::{Customer, Operator, OpsVisit, Role, StepUp, Visit, new_token, shown_parts, test_support};
use blance_common::{
    Id, Key, KeyId, ModelId, Ms, Network, OperatorId, OrderId, PriceId, ProviderId, Secret, UserId, Usr, random_base62,
};
use blance_money::{Micros, Rates, Usage};
use blance_shapes::{CapPeriod, Endpoint, KeyKind};
use blance_store::ledger::{self, AddKey, Admission, Credit, CreditFrom, Ending, Reserve, Reserved, Settle, Settled};
use blance_store::{StoreError, places};
use blance_vault::{Domain, Purpose};
use serde_json::{Value, json};

use super::TestDb;

/// A customer and what a test needs to act for them.
#[derive(Clone, Debug)]
pub struct Buyer {
    pub user: UserId,
    pub id: Id<Usr>,
    pub email: String,
    /// As it was when it was made. [`TestDb::customer_now`] reads it again.
    pub customer: Customer,
}

/// What a new customer is like.
#[derive(Clone, Debug)]
pub struct NewCustomer {
    pub email: Option<String>,
    pub verified: bool,
    pub country: Option<String>,
    /// The answer to "is the owner in a restricted country"; `None`: not asked yet.
    pub restricted_owner: Option<bool>,
    pub internal: bool,
    pub zone: String,
    /// Credit an operator adds at once. It also counts as "has paid".
    pub credit: Micros,
}

/// An API key with its secret.
#[derive(Clone, Debug)]
pub struct TestKey {
    pub row: KeyId,
    pub id: Id<Key>,
    pub user: UserId,
    pub secret: Secret<String>,
}

impl TestKey {
    /// The value of the header `Authorization`.
    pub fn bearer(&self) -> String {
        format!("Bearer {}", self.secret.expose())
    }
}

/// A model maker we are connected to.
#[derive(Clone, Copy, Debug)]
pub struct TestProvider {
    pub id: ProviderId,
    /// Row of its first key.
    pub key: i64,
}

/// What a new provider is like: on, allowed to resell, open for every country.
#[derive(Clone, Debug)]
pub struct NewProvider {
    /// `anthropic` or `openai`.
    pub wire: &'static str,
    pub preset: String,
    pub base_url: String,
    pub secret: String,
    pub state: &'static str,
    pub approved: bool,
    /// `["*"]` for everywhere.
    pub countries: Vec<String>,
    pub options: Value,
}

/// A model on sale.
#[derive(Clone, Debug)]
pub struct TestModel {
    pub id: ModelId,
    pub slug: String,
    pub price: PriceId,
    pub provider: ProviderId,
}

/// What a new model is like: Rp 1 for every token of any kind, so that numbers in tests read as rupiah.
#[derive(Clone, Debug)]
pub struct NewModel {
    pub maker: String,
    pub embedding: bool,
    pub context_tokens: u64,
    pub max_output: u64,
    pub default_output: u64,
    pub features: Vec<String>,
    pub state: &'static str,
    /// Whole rupiah for a million tokens.
    pub rates: Rates,
    /// What the provider charges us for the same, as JSON with the names of the columns.
    pub cost: Value,
    /// What the model is called at the provider; empty: the same.
    pub upstream: String,
}

/// An operator with a sign-in that has just been confirmed.
#[derive(Clone, Debug)]
pub struct Staff {
    pub row: OperatorId,
    pub operator: Operator,
    pub visit: OpsVisit,
}

impl Staff {
    /// What typing a fresh code gives.
    pub fn step_up(&self) -> StepUp {
        test_support::step_up(&self.operator)
    }
}

/// A payment order, waiting for its money.
#[derive(Clone, Debug)]
pub struct NewOrder {
    pub method: &'static str,
    pub provider: &'static str,
    pub channel: Option<String>,
    pub rupiah: i64,
    pub state: &'static str,
    pub provider_ref: Option<String>,
    pub expires_in: Duration,
}

impl TestDb {
    /// A customer with a confirmed address `<name>@example.com`, from Indonesia, without credit.
    pub async fn customer(&self, name: &str) -> Buyer {
        self.customer_with(name, |_| ()).await
    }

    pub async fn customer_with(&self, name: &str, change: impl FnOnce(&mut NewCustomer)) -> Buyer {
        let mut new = NewCustomer {
            email: Some(format!("{name}@example.com")),
            verified: true,
            country: Some("ID".to_owned()),
            restricted_owner: Some(false),
            internal: false,
            zone: "Asia/Jakarta".to_owned(),
            credit: Micros::ZERO,
        };
        change(&mut new);
        let (name, credit, email) = (name.to_owned(), new.credit, new.email.clone().unwrap_or_default());
        let user = self
            .write(move |tx| {
                let user: UserId = tx.query_row("SELECT coalesce(max(id), 0) + 1 FROM users", (), |r| r.get(0))?;
                let email = new.email.map(|e| e.to_lowercase());
                let sealed = match &email {
                    Some(email) => Some(tx.seal(Purpose::Customer, &places::user_email(user), email.as_bytes())?),
                    None => None,
                };
                let hash = email.as_ref().map(|email| tx.vault().mac(Domain::Email, email.as_bytes()));
                tx.execute(
                    "INSERT INTO users (id, public_id, username, email_enc, email_key, email_verified_at, country,
                                        account_kind, restricted_owner, internal, time_zone, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'person', ?8, ?9, ?10, ?11)",
                    rusqlite::params![
                        user,
                        Id::<Usr>::random(),
                        name,
                        sealed,
                        hash,
                        new.verified.then(|| tx.now()),
                        new.country,
                        new.restricted_owner,
                        new.internal,
                        new.zone,
                        tx.now(),
                    ],
                )?;
                ledger::open_wallet(tx, user)?;
                Ok(user)
            })
            .await;
        if credit.is_positive() {
            self.credit(user, credit).await;
        }
        let customer = self.customer_now(user).await;
        Buyer { user, id: customer.id, email, customer }
    }

    /// The customer as the database has them now.
    pub async fn customer_now(&self, user: UserId) -> Customer {
        self.read(move |c| test_support::customer(c, user)).await
    }

    /// A page view of this customer, who has just signed in.
    pub fn visit(&self, buyer: &Buyer) -> Visit {
        test_support::visit(buyer.customer.clone(), self.store.now(), Network::local())
    }

    /// Credit that an operator adds by hand.
    pub async fn credit(&self, user: UserId, amount: Micros) {
        self.write(move |tx| {
            tx.execute("INSERT INTO notes (user_id, at, text) VALUES (?1, ?2, 'for a test')", (user, tx.now()))?;
            let from = CreditFrom::Add { form: random_base62(22), note: tx.last_insert_rowid() };
            ledger::credit(tx, &Credit { user, from, amount, actor: "operator:test".to_owned() })
                .map_err(|error| StoreError::Unreadable(error.to_string()))
        })
        .await;
    }

    /// A key with a cap of Rp 50.000 in all.
    pub async fn key(&self, buyer: &Buyer) -> TestKey {
        self.key_with(buyer, |_| ()).await
    }

    pub async fn key_with(&self, buyer: &Buyer, change: impl FnOnce(&mut AddKey)) -> TestKey {
        let secret = new_token(blance_accounts::TokenKind::ApiKey);
        let (shown_prefix, shown_last4) = shown_parts(secret.expose());
        let mut new = AddKey {
            id: Id::random(),
            user: buyer.user,
            kind: KeyKind::Normal,
            name: "my-app".to_owned(),
            tile: 0,
            secret,
            shown_prefix,
            shown_last4,
            cap: Micros::rupiah(50_000),
            period: CapPeriod::Total,
            expires_at: None,
            models: None,
            addresses: None,
            device: None,
            token: None,
            spent: Micros::ZERO,
        };
        change(&mut new);
        let (id, secret) = (new.id, new.secret.clone());
        let row = self.write(move |tx| ledger::add_key(tx, &new)).await;
        TestKey { row, id, user: buyer.user, secret }
    }

    /// A provider that speaks Anthropic's format at `base_url`, for example that of a [`MockModel`](crate::MockModel).
    pub async fn provider(&self, name: &str, base_url: &str, secret: &str) -> TestProvider {
        self.provider_with(name, |new| (new.base_url, new.secret) = (base_url.to_owned(), secret.to_owned())).await
    }

    pub async fn provider_with(&self, name: &str, change: impl FnOnce(&mut NewProvider)) -> TestProvider {
        let mut new = NewProvider {
            wire: "anthropic",
            preset: "custom".to_owned(),
            base_url: "https://api.example.com".to_owned(),
            secret: "test-provider-key-0001".to_owned(),
            state: "on",
            approved: true,
            countries: vec!["*".to_owned()],
            options: json!({}),
        };
        change(&mut new);
        let name = name.to_owned();
        self.write(move |tx| {
            let now = tx.now();
            let approval = new.approved.then_some(("letter of 1 December 2026", now, "ayu"));
            tx.execute(
                "INSERT INTO providers (name, wire, preset, base_url, state, approval_ref, approval_at, approval_by,
                                        countries, policy_date, options, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, '2026-12-01', ?10, ?11, ?11)",
                rusqlite::params![
                    name,
                    new.wire,
                    new.preset,
                    new.base_url,
                    new.state,
                    approval.map(|a| a.0),
                    approval.map(|a| a.1),
                    approval.map(|a| a.2),
                    json!(new.countries).to_string(),
                    new.options.to_string(),
                    now,
                ],
            )?;
            let id = ProviderId(tx.last_insert_rowid());
            let key: i64 = tx.query_row("SELECT coalesce(max(id), 0) + 1 FROM provider_keys", (), |r| r.get(0))?;
            let sealed = tx.seal(Purpose::Provider, &places::provider_key(key, &new.base_url)?, new.secret.as_bytes())?;
            let last4: String = new.secret.chars().skip(new.secret.chars().count().saturating_sub(4)).collect();
            tx.execute(
                "INSERT INTO provider_keys (id, provider_id, secret_enc, shown_last4, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                (key, id, sealed, last4, now),
            )?;
            Ok(TestProvider { id, key })
        })
        .await
    }

    /// A chat model of this provider. Every token costs Rp 1, and costs us half of that.
    pub async fn model(&self, slug: &str, provider: TestProvider) -> TestModel {
        self.model_with(slug, provider, |_| ()).await
    }

    pub async fn model_with(
        &self,
        slug: &str,
        provider: TestProvider,
        change: impl FnOnce(&mut NewModel),
    ) -> TestModel {
        const ONE: i64 = 1_000_000;
        let mut new = NewModel {
            maker: "Maker".to_owned(),
            embedding: false,
            context_tokens: 200_000,
            max_output: 64_000,
            default_output: 32_000,
            features: ["tools", "vision", "pdf", "thinking"].map(str::to_owned).to_vec(),
            state: "on",
            rates: Rates { input: ONE, output: ONE, write_5m: ONE, write_1h: ONE, read: ONE },
            cost: json!({"input": ONE / 2, "output": ONE / 2}),
            upstream: String::new(),
        };
        change(&mut new);
        let slug = slug.to_owned();
        self.write(move |tx| {
            let now = tx.now();
            tx.execute(
                "INSERT INTO models (slug, name, maker, kind, context_tokens, max_output, default_output, features,
                                     created_at, updated_at)
                 VALUES (?1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
                rusqlite::params![
                    slug,
                    new.maker,
                    if new.embedding { "embedding" } else { "chat" },
                    i64::try_from(new.context_tokens).unwrap_or(i64::MAX),
                    i64::try_from(new.max_output).unwrap_or(i64::MAX),
                    i64::try_from(new.default_output).unwrap_or(i64::MAX),
                    json!(new.features).to_string(),
                    now,
                ],
            )?;
            let id = ModelId(tx.last_insert_rowid());
            tx.execute(
                "INSERT INTO prices (model_id, starts_at, input, output, write_5m, write_1h, read, cost, created_at, created_by)
                 VALUES (?1, 0, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'operator:test')",
                rusqlite::params![
                    id,
                    new.rates.input,
                    new.rates.output,
                    new.rates.write_5m,
                    new.rates.write_1h,
                    new.rates.read,
                    new.cost.to_string(),
                    now,
                ],
            )?;
            let price = PriceId(tx.last_insert_rowid());
            let upstream = if new.upstream.is_empty() { slug.clone() } else { new.upstream };
            tx.execute(
                "INSERT INTO routes (model_id, provider_id, upstream_model) VALUES (?1, ?2, ?3)",
                (id, provider.id, upstream),
            )?;
            // Only now: a model without a price cannot be on sale.
            tx.execute("UPDATE models SET state = ?2 WHERE id = ?1", (id, new.state))?;
            Ok(TestModel { id, slug, price, provider: provider.id })
        })
        .await
    }

    /// An operator who is signed in.
    pub async fn operator(&self, name: &str, role: Role) -> Staff {
        let name = name.to_owned();
        let (row, operator) = self
            .write(move |tx| {
                tx.execute(
                    "INSERT INTO operators (name, role, state, created_at) VALUES (?1, ?2, 'active', ?3)",
                    (name, role.as_str(), tx.now()),
                )?;
                let row = OperatorId(tx.last_insert_rowid());
                Ok((row, test_support::operator(tx, row)?))
            })
            .await;
        let visit = test_support::ops_visit(operator.clone(), self.store.now());
        let session = visit.session.as_str().to_owned();
        self.write(move |tx| {
            // It lasts longer than a real one, so that a test can let days pass.
            tx.execute(
                "INSERT INTO operator_sessions (id, operator_id, cur_hash, created_at, rotated_at, last_seen_at,
                                                expires_at, auth_at, tailnet_ip)
                 VALUES (?1, ?2, randomblob(32), ?3, ?3, ?3, ?4, ?3, '100.64.0.9')",
                (session, row, tx.now(), tx.now().plus(Duration::from_secs(400 * 24 * 60 * 60))),
            )?;
            Ok(())
        })
        .await;
        Staff { row, operator, visit }
    }

    /// An order for Rp 50.000 by QRIS that waits for its money.
    pub async fn order(&self, buyer: &Buyer) -> OrderId {
        self.order_with(buyer, |_| ()).await
    }

    pub async fn order_with(&self, buyer: &Buyer, change: impl FnOnce(&mut NewOrder)) -> OrderId {
        let mut new = NewOrder {
            method: "bank",
            provider: "tripay",
            channel: Some("QRIS2".to_owned()),
            rupiah: 50_000,
            state: "pending",
            provider_ref: Some(random_base62(16)),
            expires_in: Duration::from_secs(3_600),
        };
        change(&mut new);
        let user = buyer.user;
        self.write(move |tx| {
            let (id, now) = (OrderId::new(tx.now()), tx.now());
            tx.execute(
                "INSERT INTO orders (id, user_id, method, provider, provider_mode, channel, rupiah, state, provider_ref,
                                     created_at, updated_at, expires_at)
                 VALUES (?1, ?2, ?3, ?4, 'sandbox', ?5, ?6, ?7, ?8, ?9, ?9, ?10)",
                rusqlite::params![
                    id,
                    user,
                    new.method,
                    new.provider,
                    new.channel,
                    new.rupiah,
                    new.state,
                    new.provider_ref,
                    now,
                    now.plus(new.expires_in),
                ],
            )?;
            Ok(id)
        })
        .await
    }

    /// A request that runs and holds this many rupiah.
    pub async fn hold(&self, key: &TestKey, model: &TestModel, rupiah: u64) -> Reserved {
        let input = i64::try_from(rupiah).unwrap_or(i64::MAX);
        let reserve = Reserve {
            id: Id::random(),
            key: key.row,
            model: model.id,
            provider: model.provider,
            price: model.price,
            endpoint: Endpoint::Messages,
            streamed: true,
            // All of it stands in the input, so nothing is ever lowered. The limit of the output says what may be believed at
            // the end: a finished request never has many more tokens than it asked for.
            ask: blance_money::Ask { input: Micros::rupiah(input), output_rate: 0, asked: rupiah, floor: 0 },
            country: None,
            ip: Some("203.0.113.7".to_owned()),
            client: Some("test".to_owned()),
        };
        match self.write(move |tx| ledger::reserve(tx, &reserve)).await {
            Admission::Reserved(reserved) => reserved,
            Admission::Refused(refusal) => panic!("the request was refused: {refusal:?}"),
        }
    }

    /// A finished request with this many tokens of output. With the usual price it costs as many rupiah.
    pub async fn request(&self, key: &TestKey, model: &TestModel, tokens: u64) -> Settled {
        let held = self.hold(key, model, tokens).await;
        let usage = Usage { output: tokens, ..Usage::default() };
        let settle = Settle { usage, ..Settle::new(held.request, Ending::Ok) };
        self.write(move |tx| ledger::settle(tx, &settle)).await
    }

    /// Moves the clock.
    pub fn later(&self, by: Duration) -> Ms {
        self.clock.advance(by);
        self.store.now()
    }
}
