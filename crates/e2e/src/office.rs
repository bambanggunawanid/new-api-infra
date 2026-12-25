//! Every change that the operators' console offers, who may make it, and something of each kind to make it to
//! (30-accounts.md 12).

use std::path::Path;

use blance_accounts::operators::By;
use blance_accounts::{Accounts, Role};
use blance_common::{OrderId, Origin, random_base62};
use blance_money::Micros;
use blance_store::names::PrivacyKind;
use blance_store::places;
use blance_store::switches::{NewSwitch, Target};
use blance_testkit::Fault;
use blance_testkit::pay::{Operation, PayState};
use blance_vault::Purpose;
use rusqlite::params;

use crate::Stack;

/// Who may do it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum May {
    Everybody,
    Owners,
}
use May::{Everybody, Owners};

/// What has happened before. Stops were set at the console of the machine, so by nobody who tries here.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Before {
    Nothing,
    /// The account is on hold.
    Held,
    KeyStopped,
    Closed,
    HasSecondFactor,
    /// Made by an operator, never signed in.
    Fresh,
    /// A privacy request waits for an answer.
    Asked,
    /// A payment waits for a decision.
    ToDecide,
    /// Something is odd about a payment.
    Alert,
    /// After a restore new payments wait for the comparison.
    Restored,
    CodeOff,
    ProviderKeyOff,
    ProviderOff,
    /// A stop for this customer at this provider.
    Stopped,
}
use Before::{Nothing, Stopped};

/// One change.
#[derive(Clone, Copy, Debug)]
pub struct Action {
    /// The address with a name for each thing in it, such as `{customer}`.
    pub path: &'static str,
    pub fields: &'static [(&'static str, &'static str)],
    pub may: May,
    /// Whether whoever may do it has to type a fresh code.
    pub needs_code: bool,
    pub before: Before,
}

const fn action(path: &'static str, fields: &'static [(&'static str, &'static str)], may: May) -> Action {
    Action { path, fields, may, needs_code: false, before: Nothing }
}

impl Action {
    const fn code(self) -> Self {
        Self { needs_code: true, ..self }
    }

    const fn after(self, before: Before) -> Self {
        Self { before, ..self }
    }
}

const NOTE: (&str, &str) = ("note", "a reason for it");
const WHY: (&str, &str) = ("reason", "Please write to us.");

/// Every change to customers, money, the catalogue, stops, settings and operators. What an operator does with their own
/// sign-in is not here.
pub const ACTIONS: &[Action] = &[
    action("/customers/{customer}/add", &[("amount", "5.000"), NOTE], Everybody),
    action("/customers/{customer}/take", &[("part", "some"), ("amount", "1.000"), WHY, NOTE], Owners).code(),
    action("/customers/{customer}/edit", &[("remark", "likes tea"), ("language", "id"), NOTE], Everybody),
    action("/customers/{customer}/limits", &[("per_minute", "100"), NOTE], Owners),
    action("/customers/{customer}/internal", &[NOTE], Owners).code(),
    action("/customers/{customer}/freeze", &[WHY, NOTE], Everybody).code(),
    action("/customers/{customer}/unfreeze", &[NOTE], Owners).code().after(Before::Held),
    action("/customers/{customer}/close", &[("gives_up", "yes"), NOTE], Owners).code(),
    action("/customers/{customer}/reopen", &[NOTE], Owners).code().after(Before::Closed),
    action("/customers/{customer}/erase", &[("typed", "{customer name}"), NOTE], Owners).code(),
    action("/customers/{customer}/bar", &[NOTE], Owners).code(),
    action("/customers/{customer}/password-link", &[NOTE], Everybody).after(Before::Fresh),
    action("/customers/{customer}/second-factor", &[NOTE], Everybody).code().after(Before::HasSecondFactor),
    action("/customers/{customer}/keys/{key}/stop", &[WHY, NOTE], Everybody),
    action("/customers/{customer}/keys/{key}/allow", &[NOTE], Owners).code().after(Before::KeyStopped),
    action("/customers/{customer}/privacy", &[("kind", "export"), NOTE], Everybody),
    action("/customers/{customer}/export", &[NOTE], Owners).code(),
    action(
        "/customers/new",
        &[("username", "new-{word}"), ("country", "ID"), ("kind", "person"), ("restricted", "no"), NOTE],
        Everybody,
    ),
    action("/log/privacy/{request}", &[("state", "done"), ("answer", "Here it is.")], Owners).after(Before::Asked),
    action("/money/{order}/take-back", &[("amount", "1.000"), NOTE], Owners).code(),
    action("/money/{order}/clear-alert", &[NOTE], Everybody).after(Before::Alert),
    action("/money/unknown/assign?id={payment}", &[("customer", "{customer name}"), NOTE], Everybody),
    action("/money/unknown/settle?id={payment}", &[NOTE], Everybody),
    action("/money/compare", &[], Everybody),
    action("/money/compare/skip", &[NOTE], Owners).after(Before::Restored),
    action("/money/codes/new", &[("name", "x"), ("count", "1"), ("amount", "1.000"), ("last_day", "")], Owners).code(),
    action("/money/codes/{code}/off", &[], Owners),
    action("/money/codes/{code}/on", &[], Owners).after(Before::CodeOff),
    action("/money/codes/{code}/delete", &[], Owners),
    action(
        "/service/providers/new?preset=custom",
        &[
            ("name", "New {word}"),
            ("wire", "anthropic"),
            ("base_url", "https://api.example.com"),
            ("countries", "ID"),
            ("policy_date", "2026-12-01"),
            ("endpoints", "messages"),
            ("options", ""),
            ("label", "main"),
            ("key", "sk-a-new-key-1234"),
        ],
        Owners,
    )
    .code(),
    action("/service/providers/{provider}/edit", &[("remark", "ask for Ana")], Owners),
    action(
        "/service/providers/{provider}/move",
        &[("base_url", "https://other.example.com"), ("label", "x"), ("key", "sk-another-1234")],
        Owners,
    )
    .code(),
    action("/service/providers/{provider}/approval", &[("approval", "contract 7"), NOTE], Owners).code(),
    action("/service/providers/{provider}/off", &[NOTE], Everybody),
    action("/service/providers/{provider}/on", &[], Owners).after(Before::ProviderOff),
    action("/service/providers/{provider}/delete", &[("typed", "{provider name}")], Owners).code(),
    action("/service/providers/{provider}/keys/new", &[("label", "x"), ("key", "sk-another-1234"), ("on", "")], Owners)
        .code(),
    action("/service/providers/{provider}/keys/{provider key}/off", &[], Owners),
    action("/service/providers/{provider}/keys/{provider key}/on", &[], Owners).after(Before::ProviderKeyOff),
    action("/service/providers/{provider}/keys/{provider key}/remove", &[], Owners).code(),
    action("/service/providers/{provider}/offers", &[("models", "{offered}")], Owners),
    action(
        "/service/models/new?preset=custom",
        &[
            ("slug", "new-{word}"),
            ("name", "New"),
            ("maker", "Maker"),
            ("kind", "chat"),
            ("context_tokens", "1.000"),
            ("max_output", "500"),
            ("default_output", "100"),
        ],
        Owners,
    ),
    action("/service/models/{model}/edit", &[("name", "Another name")], Owners),
    action("/service/models/{model}/state", &[("state", "off")], Everybody),
    action("/service/models/{model}/state", &[("state", "hidden")], Owners),
    action("/service/models/{model}/price?by=rupiah", &[("input", "1.100.000"), ("output", "1.100.000")], Owners),
    // Ten times as much: accounts.md 7.1.
    action("/service/models/{model}/price?by=rupiah", &[("input", "20.000.000"), ("output", "20.000.000")], Owners)
        .code(),
    action("/service/models/{model}/prices/{price}/withdraw", &[NOTE], Owners),
    action("/service/models/{model}/routes/new", &[("provider", "{spare provider}")], Owners),
    action("/service/models/{model}/routes/{route}", &[("weight", "3")], Owners),
    action("/service/models/{model}/routes/{route}/remove", &[], Owners),
    action(
        "/service/switches/new?scope=customer_provider",
        &[("target", "{customer name}"), ("provider", "{provider}"), WHY],
        Everybody,
    ),
    action("/service/switches/lift?scope=customer_provider&target={stopped}", &[NOTE], Owners).code().after(Stopped),
    action("/service/settings/limits.count_per_minute", &[("value", "{number}")], Owners),
    // Sign-up credit: accounts.md 7.1.
    action("/service/settings/signup.welcome_idr", &[("value", "{number}")], Owners).code(),
    action("/service/health/confirm-copy", &[("fingerprint", "{fingerprint}")], Owners),
    action("/operators/invite", &[("name", "eve-{word}"), ("role", "owner")], Owners).code(),
    action("/operators/{operator}/role", &[], Owners).code(),
    action("/operators/{operator}/login", &[("login", "somebody@example.com")], Owners).code(),
    action("/operators/{operator}/reset-2fa", &[], Owners).code(),
    action("/operators/{operator}/off", &[], Owners).code(),
];

/// An action with real things in its address and fields.
#[derive(Clone, Debug)]
pub struct Scene {
    pub path: String,
    pub fields: Vec<(String, String)>,
}

impl Scene {
    /// The address without its query: where the form is sent.
    pub fn to(&self) -> &str {
        self.path.split('?').next().unwrap()
    }

    pub fn fields(&self) -> Vec<(&str, &str)> {
        self.fields.iter().map(|(name, value)| (name.as_str(), value.as_str())).collect()
    }
}

/// The things that an action names, made when they are named.
struct Things<'a> {
    stack: &'a Stack,
    word: String,
    made: Vec<(&'static str, String)>,
}

impl Things<'_> {
    #[expect(clippy::needless_pass_by_value, reason = "a list of names and values is read more easily")]
    fn know(&mut self, name: &'static str, value: impl ToString) -> String {
        self.made.push((name, value.to_string()));
        value.to_string()
    }

    fn known(&self, name: &str) -> Option<String> {
        self.made.iter().find(|(known, _)| *known == name).map(|(_, value)| value.clone())
    }

    async fn customer(&mut self) {
        let name = format!("c-{}", self.word);
        let person = self.stack.customer_with_credit(&name, 5_000_000).await;
        let key = self.stack.db.key(&person.buyer).await;
        let order = self.stack.db.order_with(&person.buyer, |new| new.rupiah = 50_000).await;
        self.know("customer", person.buyer.id);
        self.know("customer name", name);
        self.know("customer row", person.buyer.user.0);
        self.know("key", key.id);
        self.know("order", order);
    }

    async fn provider(&mut self) {
        let (db, model) = (&self.stack.db, &self.stack.outside.model);
        let name = format!("Maker {}", self.word);
        let provider = db.provider(&name, &model.url(), model.key()).await;
        let other = db.provider(&format!("Other {}", self.word), &model.url(), model.key()).await;
        let (slug, url) = (format!("model-{}", self.word), model.url());
        let sold = db.model(&slug, provider).await;
        let spare = db.provider(&format!("Spare {}", self.word), &model.url(), model.key()).await;
        let (route, price, second) = db
            .write(move |tx| {
                let later = tx.now().plus(std::time::Duration::from_secs(30 * 86_400));
                let sql = "INSERT INTO prices (model_id, starts_at, input, output, write_5m, write_1h, read, cost, created_at, created_by)
                           SELECT model_id, ?2, input, output, write_5m, write_1h, read, cost, created_at, created_by
                           FROM prices WHERE model_id = ?1";
                tx.execute(sql, params![sold.id, later])?;
                let price = tx.last_insert_rowid();
                // A second way and a second key: the last one of either cannot go.
                let sql = "INSERT INTO routes (model_id, provider_id, upstream_model) VALUES (?1, ?2, 'another-name')";
                tx.execute(sql, params![sold.id, other.id])?;
                let route = tx.last_insert_rowid();
                let key: i64 = tx.query_row("SELECT max(id) + 1 FROM provider_keys", (), |r| r.get(0))?;
                let sealed = tx.seal(Purpose::Provider, &places::provider_key(key, &url)?, b"sk-second-key-0002")?;
                let sql = "INSERT INTO provider_keys (id, provider_id, label, secret_enc, shown_last4, created_at)
                           VALUES (?1, ?2, 'second', ?3, '0002', ?4)";
                tx.execute(sql, params![key, provider.id, sealed, tx.now()])?;
                Ok((route, price, key))
            })
            .await;
        self.know("provider", provider.id.0);
        self.know("provider name", name);
        self.know("spare provider", spare.id.0);
        self.know("provider key", second);
        self.know("model", slug);
        self.know("route", route);
        self.know("price", price);
    }

    /// The value for a name. Things that belong together are made together.
    async fn value(&mut self, name: &str) -> String {
        if let Some(value) = self.known(name) {
            return value;
        }
        let db = &self.stack.db;
        match name {
            "customer" | "customer name" | "customer row" | "key" | "order" => self.customer().await,
            "provider" | "provider name" | "provider key" | "spare provider" | "model" | "route" | "price" => {
                self.provider().await;
            }
            "code" => {
                self.stack.top_up_code(10_000).await;
                let id = db.one::<i64>("SELECT max(id) FROM topup_codes").await;
                self.know("code", id);
            }
            "payment" => {
                let order = OrderId::new(self.stack.now()).to_string();
                self.stack.outside.tripay.add(&order, 80_000, PayState::Paid);
                let door = format!("{}/api/pay/webhook/tripay", self.stack.site);
                self.stack.outside.tripay.callback(&order).to(&door).send().await;
                let sql =
                    "SELECT body ->> '$.id' FROM order_payloads WHERE kind = 'unknown' ORDER BY rowid DESC LIMIT 1";
                let id = db.one::<String>(sql).await;
                self.know("payment", id);
            }
            "operator" => {
                let name = format!("citra-{}", self.word);
                let staff = db.operator(&name, Role::Staff).await;
                let sql = "INSERT INTO totp (subject, subject_id, secret_enc, confirmed_at, created_at)
                           VALUES ('operator', #, x'00', 1, 1)";
                db.sql(sql.replace('#', &staff.row.0.to_string())).await;
                self.know("operator", name);
            }
            "word" => return self.word.clone(),
            // Never the value that stands there already: saving that again is no change.
            "number" => return (101 + self.word.bytes().map(u64::from).sum::<u64>() % 97).to_string(),
            _ => panic!("nobody knows how to make a {name}"),
        }
        self.known(name).unwrap_or_else(|| panic!("{name} was not made"))
    }

    async fn fill(&mut self, text: &str) -> String {
        let (mut out, mut rest) = (String::new(), text);
        while let Some((before, after)) = rest.split_once('{') {
            let (name, after) = after.split_once('}').unwrap();
            out += before;
            out += &self.value(name).await;
            rest = after;
        }
        out + rest
    }

    async fn prepare(&mut self, before: Before) {
        let (stack, accounts) = (self.stack, self.stack.accounts());
        let (by, why) = (|| By::host("root"), || "a reason for it".to_owned());
        if before == Nothing {
            return;
        }
        let id = self.value("customer").await.parse().unwrap();
        let row = self.value("customer row").await;
        match before {
            Nothing => {}
            Before::Held => accounts.freeze_customer(by(), id, why(), why()).await.unwrap(),
            Before::KeyStopped => {
                let key = self.value("key").await.parse().unwrap();
                accounts.block_key(by(), id, key, why(), why()).await.unwrap();
            }
            Before::Closed => {
                accounts.close_customer(by(), id, Some(Micros::rupiah(5_000_000)), why()).await.unwrap();
            }
            Before::HasSecondFactor => {
                let sql = "INSERT INTO totp (subject, subject_id, secret_enc, confirmed_at, created_at)
                           VALUES ('user', #, x'00', 1, 1)";
                stack.db.sql(sql.replace('#', &row)).await;
            }
            Before::Fresh => {
                let sql = "UPDATE users SET password_enc = NULL, last_sign_in_at = NULL WHERE id = ";
                stack.db.sql(format!("{sql}{row}")).await;
            }
            Before::Asked => {
                accounts.note_privacy(by(), id, PrivacyKind::Export, why()).await.unwrap();
                let request = stack.db.one::<i64>("SELECT max(id) FROM privacy_requests").await;
                self.know("request", request);
            }
            Before::ToDecide => {
                let order = self.value("order").await;
                let sql = "UPDATE orders SET state = 'needs_review', review_reason = 'underpaid',
                                  received = '{\"rupiah\": 45000, \"share\": \"0.9\"}' WHERE id = ";
                stack.db.sql(format!("{sql}'{order}'")).await;
            }
            Before::Alert => {
                let order = self.value("order").await;
                let text = "The provider gave this payment back.";
                stack.db.sql(format!("UPDATE orders SET alert = '{text}' WHERE id = '{order}'")).await;
            }
            Before::Restored => {
                // Only a list that does not work leaves this to a person: otherwise the server compares by itself, and nothing
                // waits any more.
                for till in [&*stack.outside.tripay, &*stack.outside.oxapay] {
                    till.always(Operation::List, Fault::Status(502, "bad gateway".to_owned()));
                }
                let now = stack.now();
                stack.db.write(move |tx| blance_pay::ask_for_reconcile(tx, now)).await;
            }
            Before::CodeOff => {
                let code = self.value("code").await;
                stack.db.sql(format!("UPDATE topup_codes SET state = 'off' WHERE id = {code}")).await;
            }
            Before::ProviderKeyOff => {
                let key = self.value("provider key").await;
                stack.db.sql(format!("UPDATE provider_keys SET state = 'off' WHERE id = {key}")).await;
            }
            Before::ProviderOff => {
                let id = blance_common::ProviderId(self.value("provider").await.parse().unwrap());
                accounts.switch_provider_off(by(), id, why()).await.unwrap();
            }
            Before::Stopped => {
                let provider = blance_common::ProviderId(self.value("provider").await.parse().unwrap());
                let target = Target::CustomerProvider(id, provider);
                let stop = NewSwitch { target, reason: why(), public_text: None, stop_running: false, until: None };
                accounts.set_switch(by(), stop).await.unwrap();
                let sql = "SELECT target FROM switches WHERE scope = 'customer_provider' ORDER BY set_at DESC, target DESC LIMIT 1";
                let stopped = stack.db.one::<String>(sql).await;
                self.know("stopped", stopped);
            }
        }
    }
}

impl Stack {
    /// What the server does, done by the test itself: for states that would take long to reach through pages.
    pub fn accounts(&self) -> std::sync::Arc<Accounts> {
        self.db.clock.set(self.now());
        let door = |text: &str| Origin::parse(text).unwrap();
        let config = blance_accounts::Config::new(door(&self.site), door(&self.api), door(&self.ops));
        Accounts::new(self.db.store.clone(), config)
    }

    /// Waits until the servers' picture of the catalogue, the settings and the stops holds everything that was committed
    /// before: a provider that is made now is on a list that anybody can read.
    pub async fn settled(&self) {
        let slug = format!("seen-{}", random_base62(8).to_lowercase());
        let provider = self.db.provider(&slug, "https://api.example.com", "sk-1").await;
        self.db.model(&slug, provider).await;
        let site = self.visitor();
        blance_testkit::eventually(crate::caller::PATIENCE, || {
            let mut site = site.clone();
            let slug = slug.clone();
            async move { site.get("/docs/models").await.body.contains(&slug) }
        })
        .await;
    }

    /// Makes everything that an action is about, new for every call, so that nobody else has changed it.
    pub async fn scene(&self, action: &Action) -> Scene {
        self.db.clock.set(self.now());
        self.outside.tripay.heal();
        self.outside.oxapay.heal();
        let word = random_base62(7).to_lowercase();
        let mut things = Things { stack: self, word, made: Vec::new() };
        if action.fields.iter().any(|(_, value)| *value == "{fingerprint}") {
            let status = self.command(crate::Slot::Blue, &["keys", "status"]).await.good();
            let fingerprint = status.split_whitespace().find(|word| {
                let word = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
                word.len() == 8 && word.chars().all(|c| c.is_ascii_hexdigit())
            });
            let fingerprint = fingerprint.unwrap_or_else(|| panic!("no fingerprint in {status}"));
            things.know("fingerprint", fingerprint.trim_matches(|c: char| !c.is_ascii_alphanumeric()));
        }
        things.prepare(action.before).await;
        if action.path.contains("{order}") && action.before == Nothing {
            let order: OrderId = things.value("order").await.parse().unwrap();
            self.db.paid(order).await;
        }
        let path = things.fill(action.path).await;
        if action.path.ends_with("/offers") {
            // What the stand-in has on its list and nobody serves yet.
            things.know("offered", "claude-haiku-5-5");
        }
        let mut fields = Vec::new();
        for (name, value) in action.fields {
            fields.push(((*name).to_owned(), things.fill(value).await));
        }
        if path.starts_with("/service/") {
            self.settled().await;
        }
        Scene { path, fields }
    }
}

/// An address that a crate gives to its router.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Address {
    pub path: String,
    /// Whether it can be opened.
    pub is_page: bool,
    /// Whether a form can be sent there.
    pub takes_forms: bool,
}

/// Every address of a crate, read from its sources: one that is added later is missing in the lists of the tests until
/// somebody writes down what it is for.
pub fn addresses_of(package: &str) -> Vec<Address> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(package).join("src");
    let (mut found, mut open) = (Vec::new(), vec![src]);
    while let Some(folder) = open.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                open.push(path);
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            for rest in text.split(".route(").skip(1) {
                let Some((address, how)) = rest.trim_start().strip_prefix('"').and_then(|rest| rest.split_once('"'))
                else {
                    continue;
                };
                let how = how.split(';').next().unwrap();
                let (is_page, takes_forms) = (how.contains("get("), how.contains("post("));
                found.push(Address { path: address.to_owned(), is_page, takes_forms });
            }
        }
    }
    found.sort();
    found.dedup();
    assert!(found.len() > 20, "{package} has more addresses than {found:?}");
    found
}
