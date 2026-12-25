//! The account that the designs show: Rina with Rp 202.268 left, six keys, two weeks of requests, three of them running,
//! one key stopped at its cap. It is 16:54:30 in Jakarta on Wednesday, 23 December 2026.

use blance_common::{Id, Key, Ms, OrderId};
use blance_money::{Ask, Micros, Rates, Usage};
use blance_shapes::{Code, Endpoint};
use blance_store::StoreError;
use blance_store::ledger::{self, Admission, Credit, CreditFrom, Ending, Reserve};
use serde_json::json;

use super::play::{Dice, ask};
use super::{Buyer, NewRefusals, Played, TestDb, TestKey, TestModel, TestProvider};

const RP: fn(i64) -> Micros = Micros::rupiah;

/// The account of the designs and everything around it.
#[derive(Clone, Debug)]
pub struct Sample {
    pub rina: Buyer,
    /// Cap Rp 407.500, Rp 109.536 left, two requests running.
    pub production: TestKey,
    /// Stopped at its cap of Rp 48.900 since yesterday, 21:40.
    pub batch: TestKey,
    /// Cap Rp 32.600, Rp 3.749 left, one request running.
    pub staging: TestKey,
    /// Paused, Rp 391 left.
    pub mobile: TestKey,
    pub my_app: TestKey,
    /// Not used yet.
    pub analytics: TestKey,
    /// Sonnet, Haiku, Opus, GPT mini, Gemini, DeepSeek.
    pub models: [TestModel; 6],
    pub providers: [TestProvider; 4],
    /// Rp 50.000 by bank transfer, waiting for its money.
    pub waiting: OrderId,
    /// Rp 250.000 by QRIS, credited on 17 December.
    pub credited: OrderId,
}

const SONNET: usize = 0;
const HAIKU: usize = 1;
const OPUS: usize = 2;
const MINI: usize = 3;
const GEMINI: usize = 4;
const DEEPSEEK: usize = 5;

/// Name, maker, provider, input, output and cache-read price. Writing to a cache costs a quarter more, for an hour twice.
const MODELS: [(&str, &str, usize, i64, i64, i64); 6] = [
    ("claude-sonnet-5-6", "Anthropic", 0, 48_900, 244_500, 4_890),
    ("claude-haiku-5-5", "Anthropic", 0, 16_300, 81_500, 1_630),
    ("claude-opus-5-6", "Anthropic", 0, 81_500, 407_500, 8_150),
    ("gpt-5-mini", "OpenAI", 1, 2_445, 9_780, 245),
    ("gemini-2.5-flash", "Google", 2, 4_890, 40_750, 489),
    ("deepseek-chat", "DeepSeek", 3, 4_401, 17_930, 440),
];

/// Spending of a day in rupiah: production, batch, staging, mobile; and all its requests that went well.
const DAYS: [(&str, [i64; 4], u64); 14] = [
    ("2026-12-10", [24_800, 0, 1_900, 500], 402),
    ("2026-12-11", [27_350, 0, 2_350, 718], 455),
    ("2026-12-12", [9_114, 0, 0, 0], 131),
    ("2026-12-13", [5_900, 0, 0, 0], 88),
    ("2026-12-14", [36_200, 0, 3_058, 800], 540),
    ("2026-12-15", [35_100, 0, 2_900, 900], 517),
    ("2026-12-16", [37_100, 0, 3_000, 700], 561),
    ("2026-12-17", [14_100, 0, 3_400, 1_741], 372),
    ("2026-12-18", [24_600, 0, 4_103, 2_400], 640),
    ("2026-12-19", [6_900, 0, 0, 0], 117),
    ("2026-12-20", [4_120, 0, 0, 0], 96),
    ("2026-12-21", [27_100, 26_049, 3_400, 0], 1_318),
    ("2026-12-22", [24_900, 22_851, 1_849, 0], 1_198),
    ("2026-12-23", [18_200, 0, 2_491, 0], 630),
];

/// What production spends its money on, in thousandths, and how many requests that is.
const PRODUCTION: [(usize, i64, u64); 5] =
    [(SONNET, 79_878, 412), (OPUS, 21_300, 61), (GEMINI, 10_381, 402), (DEEPSEEK, 4_000, 172), (MINI, 4_361, 1_187)];

/// The newest requests, one by one: time, id, key (0 production, 1 batch, 2 staging), model, input, output, milliseconds
/// until the first token and until the end.
type Newest = (&'static str, &'static str, usize, usize, u64, u64, i64, i64);
const NEWEST: [Newest; 16] = [
    ("2026-12-22T21:37:33", "req_rv8J39S3qaTa2eB4", 2, HAIKU, 1_480, 512, 300, 3_000),
    ("2026-12-22T21:39:11", "req_lPEZqRVc6YNUMlOh", 1, MINI, 10_977, 2_854, 800, 29_000),
    ("2026-12-22T21:39:36", "req_03s3x4zENK5Lfyx8", 1, MINI, 11_402, 3_018, 900, 31_000),
    ("2026-12-23T16:47:36", "req_fJnkQFUwu17CYWO2", 0, SONNET, 2_210, 640, 500, 7_000),
    ("2026-12-23T16:48:47", "req_5SnPvvhPL8xfnM1z", 0, MINI, 6_450, 310, 700, 4_000),
    ("2026-12-23T16:49:20", "req_gUfLfbnko3pDKFY7", 0, SONNET, 1_902, 1_106, 400, 11_000),
    ("2026-12-23T16:49:58", "req_wRbRqx5yb5tuYGAU", 2, HAIKU, 880, 97, 300, 1_000),
    ("2026-12-23T16:50:31", "req_0U0orqSygNnf2THj", 0, DEEPSEEK, 5_120, 2_204, 900, 19_000),
    ("2026-12-23T16:50:55", "req_yNIMCFH3pIoJNl1f", 0, GEMINI, 12_480, 230, 3_100, 5_000),
    ("2026-12-23T16:51:40", "req_qw37aXvAt1NVLr7H", 0, SONNET, 3_310, 842, 500, 9_000),
    ("2026-12-23T16:52:07", "req_AbEZgN2mzFi0N7t9", 2, HAIKU, 2_044, 512, 500, 4_000),
    ("2026-12-23T16:52:31", "req_8EClmbRL4JNjTEuq", 0, OPUS, 1_823, 212, 700, 3_000),
    ("2026-12-23T16:52:58", "req_kX2RmEsG7Locaava", 0, GEMINI, 4_216, 453, 2_400, 6_000),
    ("2026-12-23T16:53:36", "req_zoQpMLB6ujxpkkBx", 0, MINI, 7_809, 1_890, 600, 22_000),
    ("2026-12-23T16:53:41", "req_oNBCEujwUynawG5k", 2, HAIKU, 1_214, 283, 300, 2_000),
    ("2026-12-23T16:54:13", "req_H1zUJ6rMj0G25m8q", 0, SONNET, 2_705, 1_313, 400, 13_000),
];

/// Nine requests that failed at the provider this week. Free.
const FAILED: [(&str, usize, Code); 9] = [
    ("2026-12-18T09:12:40", GEMINI, Code::ProviderTimeout),
    ("2026-12-19T11:31:05", GEMINI, Code::ProviderTimeout),
    ("2026-12-21T10:44:10", GEMINI, Code::ProviderTimeout),
    ("2026-12-21T15:20:31", GEMINI, Code::ProviderTimeout),
    ("2026-12-22T14:02:12", GEMINI, Code::ProviderTimeout),
    ("2026-12-22T21:38:10", OPUS, Code::ProviderTimeout),
    ("2026-12-23T10:22:47", GEMINI, Code::ProviderTimeout),
    ("2026-12-23T14:35:09", GEMINI, Code::ProviderTimeout),
    ("2026-12-23T16:47:02", GEMINI, Code::ProviderTimeout),
];

const CAP_REFUSED: [&str; 14] = [
    "2026-12-22T21:41:00",
    "2026-12-22T21:44:00",
    "2026-12-22T21:52:00",
    "2026-12-22T22:10:00",
    "2026-12-22T23:30:00",
    "2026-12-23T00:12:00",
    "2026-12-23T07:14:00",
    "2026-12-23T09:12:00",
    "2026-12-23T09:48:00",
    "2026-12-23T11:05:51",
    "2026-12-23T11:42:10",
    "2026-12-23T13:11:29",
    "2026-12-23T16:51:12",
    "2026-12-23T16:53:20",
];

/// A time in Jakarta.
fn wib(text: &str) -> Ms {
    Ms::parse(&format!("{text}+07:00")).expect("a time")
}

impl TestDb {
    /// Fills an empty database with the account of the designs.
    pub async fn sample(&self) -> Sample {
        self.clock.set(wib("2026-11-01T09:00:00"));
        let (providers, models) = self.sample_models().await;
        self.clock.set(wib("2026-11-02T09:00:00"));
        let rina = self.customer("rina").await;
        // What was there before 17 December: Rp 332.992 came in, Rp 192.520 was spent, Rp 140.472 was left.
        self.credit(rina.user, RP(232_992)).await;
        let key = async |at: &str, id: &str, name: &str, tile: u32, cap: i64| {
            self.clock.set(wib(at));
            let id: Id<Key> = id.parse().expect("an id");
            self.key_with(&rina, |new| (new.id, new.name, new.tile, new.cap) = (id, name.to_owned(), tile, RP(cap)))
                .await
        };
        let production = key("2026-11-02T09:30:00", "key_AQe1j5hefCAaEsYJ", "production-backend", 0, 407_500).await;
        let staging = key("2026-11-02T09:41:00", "key_OvV5KPIkpsd2su4N", "staging", 2, 32_600).await;
        let mobile = key("2026-11-20T11:20:00", "key_K0GlJiLxQarbwYSQ", "mobile-app-test", 3, 8_150).await;

        self.clock.set(wib("2026-12-02T21:15:00"));
        let expired = self.sample_order(&rina, "TU-20261202-V5TN8E", "QRIS2", 100_000).await;
        self.clock.set(wib("2026-12-02T22:15:00"));
        self.sql(format!("UPDATE orders SET state = 'expired' WHERE id = '{expired}'")).await;

        let mut plan = Plan { dice: Dice::new(20_261_223), models: &models, requests: Vec::new() };
        let keys = [&production, &production, &staging, &mobile];
        for (day, spent, count) in &DAYS[..2] {
            plan.day(day, keys, *spent, *count);
        }
        self.play(std::mem::take(&mut plan.requests)).await;

        self.clock.set(wib("2026-12-12T19:40:00"));
        let paid = self.sample_order(&rina, "TU-20261212-JM93PA", "BCAVA", 100_000).await;
        self.clock.set(wib("2026-12-12T19:47:00"));
        self.paid(paid).await;
        let my_app = key("2026-12-12T19:58:00", "key_OWTCYys9F6vBqK3q", "my-app", 4, 16_300).await;
        plan.day_until(DAYS[2].0, keys, DAYS[2].1, DAYS[2].2, (20, 23));
        let usage = plan.usage(HAIKU, RP(130));
        plan.requests.push(Played {
            at: wib("2026-12-12T20:14:00"),
            ..Played::ok(self.store.now(), &my_app, &models[HAIKU], usage, RP(130))
        });
        for (day, spent, count) in &DAYS[3..7] {
            plan.day(day, keys, *spent, *count);
        }
        self.play(std::mem::take(&mut plan.requests)).await;

        self.clock.set(wib("2026-12-17T07:58:00"));
        let credited = self.sample_order(&rina, "TU-20261217-R7XW2C", "QRIS2", 250_000).await;
        self.clock.set(wib("2026-12-17T08:02:00"));
        self.paid(credited).await;
        // The mobile key is paused on Friday at 15:20, so its requests of that day come before.
        for (day, spent, count) in &DAYS[7..9] {
            plan.day_until(day, keys, *spent, *count, (9, 15));
        }
        plan.failed(&production);
        self.play(plan.before("2026-12-18T15:20:00")).await;
        self.clock.set(wib("2026-12-18T15:20:00"));
        self.sql(format!(
            "UPDATE api_keys SET state = 'paused', state_by = 'customer', state_at = {}, version = version + 1 WHERE id = {}",
            self.store.now().get(),
            mobile.row.0
        ))
        .await;
        for (day, spent, count) in &DAYS[9..11] {
            plan.day(day, keys, *spent, *count);
        }
        self.play(plan.before("2026-12-21T00:00:00")).await;

        let batch = key("2026-12-21T08:55:00", "key_auFbMojDSB93mdbr", "batch-import", 1, 48_900).await;
        let keys = [&production, &batch, &staging, &mobile];
        plan.newest(keys);
        plan.day(DAYS[11].0, keys, DAYS[11].1, DAYS[11].2);
        plan.day_until(DAYS[12].0, keys, DAYS[12].1, DAYS[12].2, (9, 21));
        self.play(plan.before("2026-12-22T21:40:08")).await;
        self.clock.set(wib("2026-12-22T21:40:08"));
        self.sample_stop(&batch, &models[MINI]).await;
        self.refusals(
            rina.user,
            NewRefusals {
                key: Some(batch.row),
                code: Code::KeyCap,
                model: "gpt-5-mini".to_owned(),
                at: CAP_REFUSED.iter().map(|at| wib(at)).collect(),
                tokens: Some(3_140),
                limit: Some(1_000),
                needed: Some(RP(17)),
                left: Some(Micros::ZERO),
            },
        )
        .await;
        for (code, model, needed, at) in [
            (
                Code::ModelNotAllowed,
                "claude-opus-5-6",
                RP(17),
                vec!["2026-12-22T16:20:00", "2026-12-22T16:21:30", "2026-12-23T13:46:12", "2026-12-23T13:47:02"],
            ),
            (Code::ModelNotAllowed, "claude-sonnet-5-6", RP(17), vec!["2026-12-23T10:02:44"]),
            (
                Code::KeyCap,
                "claude-sonnet-5-6",
                RP(15_795),
                vec!["2026-12-21T14:17:02", "2026-12-21T14:18:44", "2026-12-23T14:18:44"],
            ),
        ] {
            let at = at.into_iter().map(wib).collect();
            self.refusals(
                rina.user,
                NewRefusals {
                    key: Some(staging.row),
                    code,
                    model: model.to_owned(),
                    at,
                    tokens: Some(3_000),
                    limit: Some(64_000),
                    needed: Some(needed),
                    left: Some(RP(3_749)),
                },
            )
            .await;
        }
        plan.day_until(DAYS[13].0, keys, DAYS[13].1, DAYS[13].2, (8, 16));
        self.play(plan.before("2026-12-23T09:05:00")).await;
        let analytics = key("2026-12-23T09:05:00", "key_pGKcu3TIzIjwOyqn", "analytics-worker", 5, 163_000).await;
        self.play(plan.before("2026-12-23T16:35:00")).await;
        self.clock.set(wib("2026-12-23T16:35:00"));
        let waiting = self.sample_order(&rina, "TU-20261223-8QK4MZ", "BNIVA", 50_000).await;
        self.sql(format!(
            "UPDATE orders SET expires_at = {}, pay_code = '8808 1234 5678 9012' WHERE id = '{waiting}'",
            wib("2026-12-23T17:35:30").get()
        ))
        .await;
        self.play(plan.requests).await;
        for (at, id, key, model, hold) in [
            ("2026-12-23T16:54:27", "req_wRBL3VyVWyQLpk9R", &production, SONNET, 1_240),
            ("2026-12-23T16:54:29", "req_sItpxqx64wkpBa8r", &production, SONNET, 1_240),
            ("2026-12-23T16:54:30", "req_ilns2C16nQS4yLFI", &staging, HAIKU, 400),
        ] {
            self.clock.set(wib(at));
            self.sample_running(id, key, &models[model], RP(hold)).await;
        }
        let rina = Buyer { customer: self.customer_now(rina.user).await, ..rina };
        Sample { rina, production, batch, staging, mobile, my_app, analytics, models, providers, waiting, credited }
    }

    async fn sample_models(&self) -> ([TestProvider; 4], [TestModel; 6]) {
        let provider = async |name: &str, wire: &'static str| {
            self.provider_with(name, |new| (new.wire, new.preset) = (wire, name.to_lowercase())).await
        };
        let providers = [
            provider("Anthropic", "anthropic").await,
            provider("OpenAI", "openai").await,
            provider("Google", "openai").await,
            provider("DeepSeek", "anthropic").await,
        ];
        let mut models = Vec::new();
        for (slug, maker, from, input, output, read) in MODELS {
            let model = self.model_with(slug, providers[from], |new| {
                new.maker = maker.to_owned();
                new.rates = Rates { input, output, write_5m: input * 5 / 4 + 1, write_1h: input * 2, read };
                new.cost = json!({"input": input * 3 / 5, "output": output * 3 / 5, "write_5m": input * 3 / 4,
                                  "write_1h": input * 6 / 5, "read": read * 3 / 5});
            });
            models.push(model.await);
        }
        (providers, models.try_into().expect("six models"))
    }

    async fn sample_order(&self, buyer: &Buyer, id: &str, channel: &str, rupiah: i64) -> OrderId {
        let made = self.order_with(buyer, |new| (new.channel, new.rupiah) = (Some(channel.to_owned()), rupiah)).await;
        self.sql(format!("UPDATE orders SET id = '{id}' WHERE id = '{made}'")).await;
        id.parse().expect("the number of a payment")
    }

    /// The money of an order arrived: it is credited as the payment callback does it.
    pub async fn paid(&self, order: OrderId) {
        self.write(move |tx| {
            let sql =
                "UPDATE orders SET state = 'credited', credited = rupiah * 1000000, credited_at = ?2, updated_at = ?2
                       WHERE id = ?1 RETURNING user_id, credited, provider";
            let (user, amount, provider): (_, _, String) =
                tx.query_row(sql, (order, tx.now()), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            let actor = format!("payment:{provider}");
            ledger::credit(tx, &Credit { user, from: CreditFrom::Topup(order), amount, actor })
                .map_err(|error| StoreError::Unreadable(error.to_string()))
        })
        .await;
    }

    /// A request that is refused for the cap, and so stops the key.
    async fn sample_stop(&self, key: &TestKey, model: &TestModel) {
        let admission = self.sample_reserve(Id::random(), key, model, ask(RP(17), 0)).await;
        assert!(matches!(admission, Admission::Refused(_)), "the key still has room: {admission:?}");
    }

    async fn sample_running(&self, id: &str, key: &TestKey, model: &TestModel, hold: Micros) {
        let admission = self.sample_reserve(id.parse().expect("an id"), key, model, ask(hold, 0)).await;
        assert!(matches!(admission, Admission::Reserved(_)), "{id} was refused");
    }

    async fn sample_reserve(
        &self,
        id: Id<blance_common::Req>,
        key: &TestKey,
        model: &TestModel,
        ask: Ask,
    ) -> Admission {
        let reserve = Reserve {
            id,
            key: key.row,
            model: model.id,
            provider: model.provider,
            price: model.price,
            endpoint: Endpoint::Chat,
            streamed: true,
            ask,
            country: None,
            ip: Some("203.0.113.7".to_owned()),
            client: Some("openai-python".to_owned()),
        };
        self.write(move |tx| ledger::reserve(tx, &reserve)).await
    }
}

/// The requests of the sample while they are put together.
struct Plan<'a> {
    dice: Dice,
    models: &'a [TestModel; 6],
    requests: Vec<Played>,
}

impl Plan<'_> {
    fn day(&mut self, day: &str, keys: [&TestKey; 4], spent: [i64; 4], count: u64) {
        self.day_until(day, keys, spent, count, (9, 21));
    }

    /// Requests of a day between two hours, so that every key spends its amount exactly, to less than a hundredth of a
    /// rupiah: tokens have no smaller price.
    fn day_until(&mut self, day: &str, keys: [&TestKey; 4], spent: [i64; 4], count: u64, hours: (u64, u64)) {
        let total: i64 = PRODUCTION.iter().map(|p| p.1).sum();
        // One cell for each key and model: who, model, micro-rupiah, how many requests that usually is.
        let mut cells: Vec<(usize, usize, i64, u64)> = PRODUCTION
            .iter()
            .map(|(model, part, count)| {
                let amount = spent[0] * 1_000_000 / total * part;
                (0, *model, amount, count * u64::try_from(spent[0]).unwrap_or(0) / 119_920)
            })
            .collect();
        let rest = spent[0] * 1_000_000 - cells.iter().map(|c| c.2).sum::<i64>();
        cells[0].2 += rest;
        for (key, model, each) in [(1, MINI, 38), (2, HAIKU, 24), (3, MINI, 20)] {
            cells.push((key, model, spent[key] * 1_000_000, u64::try_from(spent[key] / each).unwrap_or(0)));
        }
        // What is planned already, one by one, is part of the day.
        let mut left = count;
        for planned in self.requests.iter().filter(|r| r.at >= wib(&format!("{day}T00:00:00"))) {
            if planned.at.get() >= wib(&format!("{day}T00:00:00")).get() + 86_400_000 || planned.code.is_some() {
                continue;
            }
            left = left.saturating_sub(1);
            let cell =
                cells.iter_mut().find(|c| keys[c.0].row == planned.key && self.models[c.1].id == planned.model.id);
            if let Some(cell) = cell {
                cell.2 -= cost(&planned.usage, cell.1);
                cell.3 = cell.3.saturating_sub(1);
            }
        }
        cells.retain(|c| c.2 > 0);
        let usual: u64 = cells.iter().map(|c| c.3.max(1)).sum();
        let mut shares: Vec<u64> = cells.iter().map(|c| (left * c.3.max(1) / usual).max(1)).collect();
        // The first cell is the largest customer of tokens and takes what does not divide.
        shares[0] = (shares[0] + left).saturating_sub(shares.iter().sum()).max(1);
        for ((key, model, amount, _), share) in cells.into_iter().zip(shares) {
            self.cell(day, keys[key], model, amount, share, hours, key == 1);
        }
    }

    fn cell(
        &mut self,
        day: &str,
        key: &TestKey,
        model: usize,
        amount: i64,
        count: u64,
        hours: (u64, u64),
        tight: bool,
    ) {
        let weights: Vec<i64> = (0..count).map(|_| 400 + i64::try_from(self.dice.roll(1_200)).unwrap_or(0)).collect();
        let whole: i64 = weights.iter().sum();
        let mut left = amount;
        for (n, weight) in weights.iter().enumerate() {
            let wanted = if n + 1 == weights.len() { left } else { amount / whole * weight };
            let usage = self.usage(model, Micros::new(wanted));
            let exact = cost(&usage, model);
            left -= exact;
            // Every five minutes, so that many go into one transaction.
            let minute = (self.dice.roll((hours.1 - hours.0) * 12) * 5 + hours.0 * 60).min(24 * 60 - 1);
            let at = Ms::new(wib(&format!("{day}T00:00:00")).get() + i64::try_from(minute).unwrap_or(0) * 60_000);
            let mut request = Played::ok(at, key, &self.models[model], usage, Micros::new(exact));
            if tight {
                // This key ends at its cap: nothing more than the cost fits at the end.
                request.hold = Micros::new(exact);
            }
            request.lasts = 4_000;
            self.requests.push(request);
        }
    }

    /// Tokens that cost this much, or a little less than one token less.
    fn usage(&mut self, model: usize, cost: Micros) -> Usage {
        let (_, _, _, input, output, read) = MODELS[model];
        let for_output = cost.get() / 100 * (55 + i64::try_from(self.dice.roll(25)).unwrap_or(0));
        let out = for_output / output;
        let rest = cost.get() - out * output;
        let plain = rest / input;
        let cached = (rest - plain * input) / read;
        let count = |n: i64| u64::try_from(n).unwrap_or(0);
        Usage { input: count(plain), read: count(cached), output: count(out), ..Usage::default() }
    }

    fn failed(&mut self, key: &TestKey) {
        for (at, model, code) in FAILED {
            self.requests.push(Played {
                lasts: 60_000,
                first_byte: None,
                ending: Ending::Failed,
                code: Some(code),
                hold: RP(300),
                ..Played::ok(wib(at), key, &self.models[model], Usage::default(), Micros::ZERO)
            });
        }
    }

    fn newest(&mut self, keys: [&TestKey; 4]) {
        for (at, id, key, model, input, output, first, lasts) in NEWEST {
            let usage = Usage { input, output, ..Usage::default() };
            let exact = Micros::new(cost(&usage, model));
            self.requests.push(Played {
                id: id.parse().expect("an id"),
                lasts,
                first_byte: Some(first),
                hold: if key == 1 { exact } else { exact.max(RP(1_240)) },
                ..Played::ok(wib(at), keys[key], &self.models[model], usage, exact)
            });
        }
    }

    /// Takes out what begins before this time.
    fn before(&mut self, time: &str) -> Vec<Played> {
        let (now, later) = std::mem::take(&mut self.requests).into_iter().partition(|r| r.at < wib(time));
        self.requests = later;
        now
    }
}

fn cost(usage: &Usage, model: usize) -> i64 {
    let (_, _, _, input, output, read) = MODELS[model];
    (Micros::of_tokens(usage.input, input)
        + Micros::of_tokens(usage.output, output)
        + Micros::of_tokens(usage.read, read))
    .get()
}
