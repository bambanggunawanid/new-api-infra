//! Customers in the states that the account of the designs does not have: hardly any credit, a cap for each day, very long
//! names and very large amounts, more keys than Home has room for. All on 23 December 2026 at 16:54 in Jakarta.

use blance_common::Ms;
use blance_money::{Micros, Usage};
use blance_shapes::{CapPeriod, Code};
use blance_testkit::{Buyer, NewRefusals, Played, TestKey, TestModel};

use super::Stage;

const RP: fn(i64) -> Micros = Micros::rupiah;

/// Names of 50 letters, one of them without a place to break.
pub const LONG: [&str; 3] = [
    "analytics-warehouse-nightly-embedding-export-prod1",
    "Aplikasi layanan pelanggan cabang Surabaya Timur 2",
    "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW",
];

/// A moment in Jakarta.
pub fn wib(text: &str) -> Ms {
    Ms::parse(&format!("{text}+07:00")).unwrap()
}

/// A request at this moment of December that costs about this: the price of the model decides.
fn asked(at: &str, key: &TestKey, (model, price): &(TestModel, i64), cost: i64) -> Played {
    let usage = Usage { output: u64::try_from(cost * 1_000_000 / price).unwrap(), ..Usage::default() };
    Played { hold: RP(cost + 1), ..Played::ok(wib(&format!("2026-12-{at}:00")), key, model, usage, RP(cost)) }
}

/// A key that was refused at these moments of December. `needed`: what the newest one could have cost.
fn refused(key: &TestKey, code: Code, at: &[&str], (needed, left): (i64, i64)) -> NewRefusals {
    let at = at.iter().map(|at| wib(&format!("2026-12-{at}:00"))).collect();
    let (needed, left, model) = (Some(RP(needed)), Some(RP(left)), "claude-sonnet-5-6".to_owned());
    NewRefusals { key: Some(key.row), code, model, at, tokens: Some(2_000), limit: Some(4_000), needed, left }
}

impl Stage {
    /// Two models of the sample, a dear one and a cheap one, with the price of a million tokens.
    fn two_models(&self) -> [(TestModel, i64); 2] {
        let models = &self.sample.as_ref().unwrap().models;
        [(models[0].clone(), 244_500), (models[3].clone(), 9_780)]
    }

    async fn person(&self, name: &str, since: &str, credit: i64) -> Buyer {
        self.db.clock.set(wib(&format!("2026-12-{since}:00")));
        let buyer = self.customer(name).await;
        if credit > 0 {
            self.db.credit(buyer.user, RP(credit)).await;
        }
        buyer
    }

    /// Credit of Rp 2, and the last requests were refused because they could cost more.
    pub async fn zero(&self) -> Buyer {
        let (now, [model, _]) = (self.db.store.now(), self.two_models());
        let zero = self.person("zero", "18T09:00", 20_000).await;
        let key = self.db.key_with(&zero, |new| (new.name, new.cap) = ("my-app".into(), RP(100_000))).await;
        let costs = [("18T10:00", 4_000), ("19T10:00", 6_000), ("21T10:00", 5_000), ("22T10:00", 4_998)];
        self.db.play(costs.iter().map(|(at, cost)| asked(at, &key, &model, *cost)).collect()).await;
        let new = refused(&key, Code::BalanceExhausted, &["22T11:00", "23T15:00", "23T15:01"], (1_076, 2));
        self.db.refusals(zero.user, new).await;
        self.db.clock.set(now);
        zero
    }

    /// Four keys: one with a cap for each day that is nearly spent, one that ends tomorrow, one that has expired, and one
    /// that was stopped by us.
    pub async fn low(&self) -> Buyer {
        let (now, [model, cheap]) = (self.db.store.now(), self.two_models());
        let low = self.person("low", "15T09:00", 50_000).await;
        let named = async |name: &str, tile, cap, period, end: Option<&str>| {
            let new = |new: &mut blance_store::ledger::AddKey| {
                (new.name, new.tile, new.cap, new.period) = (name.to_owned(), tile, RP(cap), period);
                new.expires_at = end.map(|end| wib(&format!("2026-12-{end}T00:00:00")));
            };
            self.db.key_with(&low, new).await
        };
        let warung = named("warung-bot", 0, 60_000, CapPeriod::Total, Some("25")).await;
        let old = named("old-bot", 2, 60_000, CapPeriod::Total, Some("19")).await;
        let daily = named("daily-bot", 1, 2_000, CapPeriod::Day, None).await;
        let leaked = named("leaked-bot", 3, 50_000, CapPeriod::Total, None).await;
        let days = (16..=23).map(|day| asked(&format!("{day}T11:00"), &warung, &model, 4_900));
        let more = [asked("17T10:00", &old, &cheap, 300), asked("23T12:00", &daily, &cheap, 1_995)];
        self.db.play(days.chain(more).collect()).await;
        let stop = "UPDATE api_keys SET state = 'blocked', state_by = 'operator'";
        let at = wib("2026-12-22T09:00:00").get();
        self.db.sql(format!("{stop}, state_at = {at} WHERE id = {}", leaked.row.0)).await;
        self.db.clock.set(now);
        low
    }

    /// The largest amounts and the longest names that there can be.
    pub async fn rich(&self) -> Buyer {
        let (now, [model, _]) = (self.db.store.now(), self.two_models());
        let rich = self.person("rich", "01T09:00", 999_999_999).await;
        let mut keys = Vec::new();
        for (n, name) in LONG.iter().enumerate() {
            let new = |new: &mut blance_store::ledger::AddKey| {
                (new.name, new.tile) = ((*name).to_owned(), u32::try_from(n).unwrap() + 3);
                new.cap = RP([999_999_999, 123_456_789, 500_000_000][n]);
                new.period = [CapPeriod::Month, CapPeriod::Total, CapPeriod::Total][n];
            };
            keys.push(self.db.key_with(&rich, new).await);
        }
        let costs = [
            ("15T10:00", 0, 111_111_111),
            ("18T10:00", 1, 100_000_000),
            ("20T10:00", 2, 7),
            ("22T10:00", 1, 23_456_780),
            ("23T10:00", 0, 111_111_010),
        ];
        self.db.play(costs.iter().map(|(at, key, cost)| asked(at, &keys[*key], &model, *cost)).collect()).await;
        self.db.credit(rich.user, RP(345_678_901)).await;
        for key in &keys[1..] {
            let new = refused(key, Code::KeyCap, &["22T11:00", "23T15:00"], (1_076, 9));
            self.db.refusals(rich.user, new).await;
        }
        self.db.clock.set(now);
        rich
    }

    /// Sixty-one keys, of which eight are near their caps.
    pub async fn many(&self) -> Buyer {
        let (now, [_, cheap]) = (self.db.store.now(), self.two_models());
        let many = self.person("many", "10T09:00", 500_000).await;
        let mut played = Vec::new();
        for n in 0..61_i64 {
            let new = |new: &mut blance_store::ledger::AddKey| {
                (new.name, new.tile) = (format!("worker-{n:02}"), u32::try_from(n).unwrap());
                new.cap = RP(5_000 + 1_000 * n);
            };
            let key = self.db.key_with(&many, new).await;
            if n % 4 != 3 {
                let cost = if n < 11 { 4_990 + 1_000 * n } else { 900 + 37 * n };
                played.push(asked(&format!("{}T{:02}:10", 17 + n % 7, 8 + n % 7), &key, &cheap, cost));
            }
        }
        self.db.play(played).await;
        self.db.clock.set(now);
        many
    }
}
