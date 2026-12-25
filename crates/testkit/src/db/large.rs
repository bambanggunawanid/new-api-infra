//! A service that has been running for forty days: eight customers in different time zones, one of them with most of the
//! traffic, two providers, payments, top-up codes, refusals and an operators' log. Everything about money went through the
//! ledger, so its numbers can be checked against each other.

use std::sync::Arc;
use std::time::Duration;

use blance_accounts::{Actor, Entry, Role, audit};
use blance_common::{Id, KeyId, Ms, OrderId};
use blance_money::{Micros, Price, Rates, Usage};
use blance_shapes::{CapPeriod, Code, Endpoint};
use blance_store::ledger::{self, Admission, Credit, CreditFrom, Debit, DebitFor, Ending, Reserve, Settle};
use blance_store::names::StateBy;
use blance_store::{StoreError, Tx};
use serde_json::json;

use super::play::{Dice, ask};
use super::{Buyer, NewRefusals, Staff, TestDb, TestKey, TestModel, TestProvider};

const RP: fn(i64) -> Micros = Micros::rupiah;
const HOUR: i64 = 3_600_000;
const DAYS: i64 = 40;
/// Moments in an hour at which requests begin.
const TICKS: i64 = 2;

/// What [`TestDb::large`] made.
#[derive(Clone, Debug)]
pub struct Large {
    /// The first has two thirds of all requests. The sixth is erased, the seventh on hold, the eighth never did anything.
    pub buyers: Vec<Buyer>,
    /// Keys by customer. The last key of the first customer is deleted.
    pub keys: Vec<Vec<TestKey>>,
    pub models: Vec<TestModel>,
    pub providers: [TestProvider; 2],
    pub owner: Staff,
    /// When the first request began.
    pub start: Ms,
}

/// How much of the traffic a customer makes, and where.
const CUSTOMERS: [(&str, &str, u64, usize); 8] = [
    ("niaga", "Asia/Jakarta", 66, 7),
    ("brooklyn", "America/New_York", 12, 3),
    ("kiwi", "Pacific/Auckland", 8, 2),
    ("greenwich", "Europe/London", 6, 2),
    ("makassar", "Asia/Makassar", 4, 1),
    ("pergi", "Asia/Jakarta", 3, 1),
    ("beku", "Asia/Jakarta", 1, 1),
    ("diam", "Asia/Jakarta", 0, 0),
];

const MODELS: [(&str, usize, i64, i64); 6] = [
    ("claude-haiku-5-5", 0, 16_300, 81_500),
    ("claude-sonnet-5-6", 0, 48_900, 244_500),
    ("claude-opus-5-6", 0, 81_500, 407_500),
    ("gpt-5-mini", 1, 2_445, 9_780),
    ("gpt-5", 1, 20_375, 163_000),
    ("text-embedding-3", 1, 326, 0),
];

/// Work by hour of the day in Jakarta.
const BUSY: [u64; 24] = [2, 1, 1, 1, 1, 2, 4, 8, 14, 18, 20, 18, 12, 16, 20, 20, 18, 14, 10, 9, 8, 7, 5, 3];

/// A request that waits to be settled: the row, and how it ended.
type Open = Vec<(blance_common::RequestId, usize)>;

/// A request that was planned.
#[derive(Clone, Debug)]
struct Plan {
    reserve: Reserve,
    settle: Settle,
}

impl TestDb {
    /// Fills an empty database with this many requests of the last forty days. The clock ends where it was.
    pub async fn large(&self, requests: u64) -> Large {
        let end = self.store.now();
        let start = Ms::new(end.get() - end.get().rem_euclid(HOUR) - DAYS * 24 * HOUR);
        self.clock.set(Ms::new(start.get() - 24 * HOUR));
        let owner = self.operator("ayu", Role::Owner).await;
        let providers = [
            self.provider_with("Anthropic", |_| ()).await,
            self.provider_with("OpenAI", |new| new.wire = "openai").await,
        ];
        let mut models = Vec::new();
        for (slug, provider, input, output) in MODELS {
            let model = self.model_with(slug, providers[provider], |new| {
                new.embedding = output == 0;
                (new.max_output, new.default_output) = if output == 0 { (0, 0) } else { (64_000, 32_000) };
                new.rates = Rates { input, output, write_5m: input * 2, write_1h: input * 2, read: input / 10 };
                new.cost = json!({"input": input / 2, "output": output / 2, "write_5m": input, "write_1h": input,
                                  "read": input / 20});
            });
            models.push(model.await);
        }
        let (mut buyers, mut keys) = (Vec::new(), Vec::new());
        for (name, zone, _, count) in CUSTOMERS {
            let buyer = self.customer_with(name, |new| new.zone = zone.to_owned()).await;
            let mut own = Vec::new();
            for n in 0..count {
                let period = [CapPeriod::Total, CapPeriod::Day, CapPeriod::Week, CapPeriod::Month][n % 4];
                let key = self.key_with(&buyer, |new| {
                    (new.name, new.tile) = (format!("{name}-{n}"), u32::try_from(n).unwrap_or(0));
                    (new.cap, new.period) = (RP(90_000_000), period);
                });
                own.push(key.await);
            }
            buyers.push(buyer);
            keys.push(own);
        }
        let large = Large { buyers, keys, models, providers, owner, start };
        let mut dice = Dice::new(40);
        self.large_traffic(&large, requests, end, &mut dice).await;
        self.clock.set(end);
        self.large_rest(&large).await;
        large
    }

    async fn large_traffic(&self, large: &Large, requests: u64, end: Ms, dice: &mut Dice) {
        let mut ticks = Vec::new();
        let mut at = large.start.get();
        while at < end.get() {
            let hour = usize::try_from((at / HOUR + 7) % 24).unwrap_or(0);
            let seconds = i64::try_from(dice.roll(300)).unwrap_or(0) * 1_000;
            ticks.push((at + seconds, BUSY[hour]));
            at += HOUR / TICKS;
        }
        let weight: u64 = ticks.iter().map(|t| t.1).sum();
        let (mut planned, mut seen, mut day) = (0, 0, -1);
        for (at, busy) in ticks {
            if at >= end.get() - 60_000 {
                break;
            }
            seen += busy;
            let count = requests * seen / weight - planned;
            planned += count;
            self.clock.set(Ms::new(at));
            let today = (at - large.start.get()) / (24 * HOUR);
            if today != day {
                day = today;
                self.large_day(large, day).await;
            }
            let plans: Vec<Plan> = (0..count).map(|_| plan(large, day, dice)).collect();
            self.large_moment(plans).await;
        }
        // What rounding left over, a minute before the end.
        self.clock.set(Ms::new(end.get() - 60_000));
        let plans = (planned..requests).map(|_| plan(large, DAYS - 1, dice)).collect();
        self.large_moment(plans).await;
    }

    /// Requests that begin together, and end together some seconds later.
    async fn large_moment(&self, plans: Vec<Plan>) {
        if plans.is_empty() {
            return;
        }
        let plans = Arc::new(plans);
        let begun = plans.clone();
        let open: Open = self
            .write(move |tx| {
                let mut open = Vec::new();
                for (n, plan) in begun.iter().enumerate() {
                    match ledger::reserve(tx, &plan.reserve)? {
                        Admission::Reserved(held) => open.push((held.request, n)),
                        Admission::Refused(refusal) => panic!("refused: {refusal:?}"),
                    }
                }
                Ok(open)
            })
            .await;
        let first_byte = self.store.now().plus(Duration::from_millis(600));
        self.clock.advance(Duration::from_secs(9));
        self.write(move |tx| {
            for (request, n) in open {
                let settle = Settle { request, first_byte_at: Some(first_byte), ..plans[n].settle.clone() };
                ledger::settle(tx, &settle)?;
            }
            Ok(())
        })
        .await;
    }

    /// Credit, payments and log of a day.
    async fn large_day(&self, large: &Large, day: i64) {
        let (buyers, visit) = (large.buyers.clone(), large.owner.visit.clone());
        self.write(move |tx| {
            for (n, buyer) in buyers.iter().enumerate().take(7) {
                let rupiah = [2_000_000, 500_000, 400_000, 300_000, 250_000, 200_000, 100_000][n];
                // Everybody pays at the beginning, then once in some days.
                if day == 0 || (day + i64::try_from(n).unwrap_or(0)) % 5 == 0 {
                    let rupiah = if day == 0 { rupiah * 5 } else { rupiah };
                    let id = insert_order(tx, buyer, rupiah, "credited")?;
                    topup(tx, buyer, id, rupiah)?;
                }
                if day % 7 == 3 {
                    insert_order(tx, buyer, 50_000, ["expired", "cancelled", "failed"][n % 3])?;
                }
            }
            for _ in 0..30 {
                let entry = Entry::new(Actor::Operator(&visit), "customer.seen", ("customer", "usr_0000000000000000"));
                audit(tx, &entry)?;
            }
            if day % 10 == 9 {
                tx.execute("INSERT INTO notes (at, text) VALUES (?1, 'for a test')", [tx.now()])?;
                let why = DebitFor::Take { form: format!("take-{day}-0000000000000"), note: tx.last_insert_rowid() };
                let take = Debit { user: buyers[0].user, why, amount: RP(12_345), actor: "operator:ayu".to_owned() };
                ledger::debit(tx, &take).map_err(|error| StoreError::Unreadable(error.to_string()))?;
            }
            Ok(())
        })
        .await;
        if day == 25 {
            let gone = large.keys[0].last().expect("a key").row;
            self.write(move |tx| ledger::close_key(tx, gone, StateBy::Customer, None)).await;
        }
        if day == 30 {
            let user = large.buyers[5].user.0;
            self.sql(format!(
                "UPDATE users SET state = 'erased', username = 'erased-{user}', email_enc = NULL, email_key = NULL
                 WHERE id = {user}"
            ))
            .await;
        }
        if day == 35 {
            self.sql(format!("UPDATE users SET state = 'frozen' WHERE id = {}", large.buyers[6].user.0)).await;
        }
        let midnight = self.store.now();
        for (n, buyer) in large.buyers.iter().enumerate().take(3) {
            for (code, model, times) in
                [(Code::KeyCap, "gpt-5", 40), (Code::ModelNotAllowed, "", 6), (Code::RateLimited, "gpt-5-mini", 90)]
            {
                let at = (0..times).map(|t| midnight.plus(Duration::from_secs(t * 71))).collect();
                let new = NewRefusals {
                    key: Some(large.keys[n][0].row),
                    code,
                    model: model.to_owned(),
                    at,
                    tokens: Some(900),
                    limit: Some(4_096),
                    needed: Some(RP(700)),
                    left: Some(RP(3)),
                };
                self.refusals(buyer.user, new).await;
            }
        }
    }

    /// Codes, a payment taken back in part, and what runs now.
    async fn large_rest(&self, large: &Large) {
        let buyers = large.buyers.clone();
        self.write(move |tx| {
            for n in 0..300_i64 {
                tx.execute(
                    "INSERT INTO topup_codes (batch, name, code_hash, shown_last4, amount, created_at, created_by)
                     VALUES (?1, 'December', ?2, 'AB2C', 50000000000, ?3, 'operator:ayu')",
                    (format!("b{}", n / 100), format!("{n:032}").into_bytes(), tx.now()),
                )?;
            }
            let order = insert_order(tx, &buyers[1], 100_000, "credited")?;
            topup(tx, &buyers[1], order, 100_000)?;
            let why = DebitFor::Reversal(order);
            let back = Debit { user: buyers[1].user, why, amount: RP(40_000), actor: "operator:ayu".to_owned() };
            ledger::debit(tx, &back).map_err(|error| StoreError::Unreadable(error.to_string()))?;
            tx.execute("UPDATE orders SET state = 'reversed', taken_back = 40000000000 WHERE id = ?1", [order])?;
            insert_order(tx, &buyers[0], 75_000, "pending")?;
            insert_order(tx, &buyers[2], 60_000, "needs_review")?;
            Ok(())
        })
        .await;
        self.hold(&large.keys[0][0], &large.models[1], 1_240).await;
        self.hold(&large.keys[0][1], &large.models[0], 400).await;
    }
}

fn insert_order(tx: &Tx, buyer: &Buyer, rupiah: i64, state: &str) -> Result<OrderId, StoreError> {
    let (id, now) = (OrderId::new(tx.now()), tx.now());
    let credited = if state == "credited" { rupiah * 1_000_000 } else { 0 };
    tx.execute(
        "INSERT INTO orders (id, user_id, method, provider, provider_mode, channel, rupiah, state, provider_ref, fee,
                             created_at, updated_at, expires_at, credited, credited_at)
         VALUES (?1, ?2, 'bank', 'tripay', 'sandbox', 'QRIS2', ?3, ?4, ?1, ?5, ?6, ?6, ?7, ?8, ?9)",
        rusqlite::params![
            id,
            buyer.user,
            rupiah,
            state,
            rupiah * 7_000,
            now,
            now.plus(Duration::from_secs(3_600)),
            credited,
            (credited > 0).then_some(now),
        ],
    )?;
    Ok(id)
}

fn topup(tx: &Tx, buyer: &Buyer, order: OrderId, rupiah: i64) -> Result<(), StoreError> {
    let from = CreditFrom::Topup(order);
    let credit = Credit { user: buyer.user, from, amount: RP(rupiah), actor: "payment:tripay".to_owned() };
    ledger::credit(tx, &credit).map_err(|error| StoreError::Unreadable(error.to_string()))?;
    Ok(())
}

fn plan(large: &Large, day: i64, dice: &mut Dice) -> Plan {
    let customer = loop {
        let n = dice.pick(&CUSTOMERS.map(|c| c.2));
        if !(n == 5 && day >= 30 || n == 6 && day >= 35) {
            break n;
        }
    };
    let keys = &large.keys[customer];
    // The last key of the first customer was deleted on day 25.
    let live = if customer == 0 && day >= 25 { keys.len() - 1 } else { keys.len() };
    let key: KeyId = keys[dice.pick(&[40, 22, 14, 10, 7, 4, 3][..live])].row;
    let which = dice.pick(&[34, 26, 6, 24, 8, 2]);
    let (_, _, input, output) = MODELS[which];
    let model = &large.models[which];
    let usage = Usage {
        input: 200 + dice.roll(4_000),
        read: if dice.roll(3) == 0 { dice.roll(20_000) } else { 0 },
        output: if output == 0 { 0 } else { 40 + dice.roll(1_200) },
        ..Usage::default()
    };
    let rates = Rates { input, output, write_5m: input * 2, write_1h: input * 2, read: input / 10 };
    let price = Price::Tokens { base: rates, long: None };
    let hold = Micros::new(price.cost(&usage).get() * 3 / 2);
    let (ending, code) = match dice.roll(1_000) {
        0..12 => (Ending::Failed, Some(Code::ProviderTimeout)),
        12..18 => (Ending::Failed, Some(Code::ProviderBusy)),
        18..25 => (Ending::Cut, Some(Code::ProviderUnreachable)),
        25..34 => (Ending::Left, None),
        34..37 => (Ending::Stopped, None),
        _ => (Ending::Ok, None),
    };
    let endpoint = if output == 0 { Endpoint::Embeddings } else { Endpoint::Messages };
    let reserve = Reserve {
        id: Id::random(),
        key,
        model: model.id,
        provider: model.provider,
        price: model.price,
        endpoint,
        streamed: output > 0,
        ask: ask(hold, usage.output),
        country: None,
        ip: None,
        client: Some("claude-code".to_owned()),
    };
    let settle = Settle {
        usage: if ending == Ending::Failed { Usage::default() } else { usage },
        http_status: Some(code.map_or(200, |code| code.info().http)),
        error_code: code.map(|code| code.as_str().to_owned()),
        estimated: ending == Ending::Left,
        ..Settle::new(blance_common::RequestId(0), ending)
    };
    Plan { reserve, settle }
}
