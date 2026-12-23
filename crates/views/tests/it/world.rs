//! Two customers with twelve days of traffic that nobody has arranged.

use std::time::Duration;

use blance_common::{Ms, random_base62};
use blance_money::Usage;
use blance_shapes::{CapPeriod, Code};
use blance_store::StoreError;
use blance_store::ledger::{self, Debit, DebitFor, Ending};
use blance_store::names::StateBy;
use blance_testkit::{Buyer, NewRefusals, Played, TestDb, TestKey, TestModel};

use crate::RP;

const DAY: i64 = 86_400_000;

/// Numbers that look random and are the same in every run.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, below: u32) -> u32 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        u32::try_from(self.0 >> 33).unwrap() % below
    }

    fn pick<'a, T>(&mut self, from: &'a [T]) -> &'a T {
        &from[self.roll(u32::try_from(from.len()).unwrap()) as usize]
    }
}

pub struct World {
    pub db: TestDb,
    pub who: Buyer,
    pub keys: Vec<TestKey>,
    pub models: Vec<TestModel>,
    pub other: Buyer,
    pub other_key: TestKey,
}

/// Two customers with the same traffic at the same moments, 12 days long. Many requests run over midnight.
pub async fn world(zone: &str, seed: u64) -> World {
    let db = TestDb::new();
    let end = db.store.now().get();
    db.clock.set(Ms::new(end - 12 * DAY - 17 * 60_000));
    let who = db.customer_with("rina", |new| (new.zone, new.credit) = (zone.to_owned(), RP(900_000))).await;
    let other = db.customer_with("budi", |new| new.credit = RP(900_000)).await;
    let provider = db.provider_with("Anthropic", |_| ()).await;
    let models = vec![db.model("a-model", provider).await, db.model("b-model", provider).await];
    let mut keys = Vec::new();
    for period in [CapPeriod::Total, CapPeriod::Day, CapPeriod::Week] {
        keys.push(db.key_with(&who, |new| (new.cap, new.period) = (RP(900_000), period)).await);
    }
    let other_key = db.key_with(&other, |new| new.cap = RP(900_000)).await;
    let mut dice = Dice(seed);
    let mut all = Vec::new();
    for n in 0..420_i64 {
        let at = Ms::new(end - 12 * DAY + n * (12 * DAY / 430) + i64::from(dice.roll(1_800_000)));
        let mine = dice.roll(4) > 0;
        let key = if mine { dice.pick(&keys) } else { &other_key };
        let model = dice.pick(&models);
        let usage = Usage {
            input: u64::from(dice.roll(300)),
            read: u64::from(dice.roll(200)),
            write_5m: u64::from(dice.roll(50)),
            output: 1 + u64::from(dice.roll(900)),
            ..Usage::default()
        };
        let cost = RP(i64::try_from(usage.input + usage.read + usage.write_5m + usage.output).unwrap());
        let mut played = Played::ok(at, key, model, usage, cost);
        played.lasts = if dice.roll(3) == 0 { 50 * 60_000 } else { 3_000 };
        // Sometimes the reservation was too small: it is raised at the end.
        if dice.roll(5) == 0 {
            played.hold = RP(4_200);
        }
        played.ending = *dice.pick(&[
            Ending::Ok,
            Ending::Ok,
            Ending::Ok,
            Ending::Left,
            Ending::Cut,
            Ending::Stopped,
            Ending::Failed,
        ]);
        if played.ending == Ending::Failed {
            played.code = Some(Code::InvalidRequest);
        }
        all.push(played);
    }
    let world = World { db, who, keys, models, other, other_key };
    for part in all.chunks(140) {
        world.db.play(part.to_vec()).await;
        world.move_money(&mut dice).await;
    }
    for n in 0..60 {
        let at = Ms::new(end - i64::from(dice.roll(12 * 24 * 60)) * 60_000);
        let mine = n % 3 > 0;
        let new = NewRefusals {
            key: Some(if mine { world.keys[n % 3].row } else { world.other_key.row }),
            code: [Code::KeyCap, Code::BalanceExhausted][n % 2],
            model: (*dice.pick(&["a-model", "b-model", ""])).to_owned(),
            at: vec![at],
            tokens: None,
            limit: None,
            needed: None,
            left: None,
        };
        world.db.refusals(if mine { world.who.user } else { world.other.user }, new).await;
    }
    world.db.clock.set(Ms::new(end));
    world.db.hold(&world.keys[0], &world.models[0], 2_000).await;
    world.db.hold(&world.other_key, &world.models[0], 3_000).await;
    let gone = world.keys[1].row;
    world.db.write(move |tx| ledger::close_key(tx, gone, StateBy::Customer, None)).await;
    world
        .db
        .sql(format!("UPDATE api_keys SET name = 'renamed key with words' WHERE id = {}", world.keys[2].row.0))
        .await;
    world.db.is_sound().await;
    world
}

impl World {
    async fn move_money(&self, dice: &mut Dice) {
        for user in [self.who.user, self.other.user] {
            let (more, less) = (RP(1 + i64::from(dice.roll(9_000))), RP(1 + i64::from(dice.roll(5_000))));
            self.db.credit(user, more).await;
            self.db
                .write(move |tx| {
                    let why = DebitFor::Take { form: random_base62(22), note: 1 };
                    ledger::debit(tx, &Debit { user, why, amount: less, actor: "operator:x".to_owned() })
                        .map_err(|error| StoreError::Unreadable(error.to_string()))
                })
                .await;
        }
        self.db.later(Duration::from_secs(60));
    }
}
