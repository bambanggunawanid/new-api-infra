//! Any order of callbacks, checks, cancels, ends, decisions and take-backs, on two servers: the ledger is always right,
//! every order is credited at most once, and only moves from the table happen.

use std::time::Duration;

use blance_accounts::Role;
use blance_common::OrderId;
use blance_money::Micros;
use blance_pay::state::{By, may_move};
use blance_pay::{Decision, Outcome};
use blance_shapes::OrderState;
use blance_testkit::pay::{Operation, PayState};
use blance_testkit::{Buyer, Fault, Staff};
use proptest::prelude::*;
use proptest::test_runner::{Config, TestRunner};

use crate::common::{Shop, bank, form};

#[derive(Clone, Copy, Debug)]
enum Step {
    Start {
        crypto: bool,
    },
    /// The provider's state changes, and it may say so once, twice or not at all.
    Provider {
        order: usize,
        state: PayState,
        callbacks: usize,
    },
    /// A signed callback that says something else than the provider.
    Lie {
        order: usize,
    },
    Fault {
        create: bool,
        lost: bool,
    },
    Receives {
        order: usize,
        share: i64,
    },
    Poll,
    Later {
        minutes: u64,
    },
    Cancel {
        order: usize,
    },
    Look {
        order: usize,
    },
    Decide {
        order: usize,
        decision: usize,
    },
    Reverse {
        order: usize,
        rupiah: i64,
    },
    Clear {
        order: usize,
    },
    Ask {
        order: usize,
    },
}

fn steps() -> impl Strategy<Value = Vec<(bool, Step)>> {
    use PayState::*;
    let states =
        prop::sample::select(vec![Waiting, Paid, Paid, Paid, Underpaid, ManuallyAccepted, Expired, Failed, Refunded]);
    let order = 0..6usize;
    let step = prop_oneof![
        3 => any::<bool>().prop_map(|crypto| Step::Start { crypto }),
        6 => (order.clone(), states, 0..3usize).prop_map(|(order, state, callbacks)| Step::Provider { order, state, callbacks }),
        1 => order.clone().prop_map(|order| Step::Lie { order }),
        1 => (any::<bool>(), any::<bool>()).prop_map(|(create, lost)| Step::Fault { create, lost }),
        1 => (order.clone(), 8_000..12_000i64).prop_map(|(order, share)| Step::Receives { order, share }),
        2 => Just(Step::Poll),
        3 => (1..90u64).prop_map(|minutes| Step::Later { minutes }),
        1 => order.clone().prop_map(|order| Step::Cancel { order }),
        1 => order.clone().prop_map(|order| Step::Look { order }),
        3 => (order.clone(), 0..3usize).prop_map(|(order, decision)| Step::Decide { order, decision }),
        2 => (order.clone(), 1..150_000i64).prop_map(|(order, rupiah)| Step::Reverse { order, rupiah }),
        1 => order.clone().prop_map(|order| Step::Clear { order }),
        1 => order.prop_map(|order| Step::Ask { order }),
    ];
    prop::collection::vec((any::<bool>(), step), 4..24)
}

struct Run {
    shop: Shop,
    other: Shop,
    budi: Buyer,
    ayu: Staff,
}

impl Run {
    async fn order(&self, at: usize) -> Option<(OrderId, bool)> {
        let sql = "SELECT id, method = 'crypto' FROM orders ORDER BY created_at, id";
        let all: Vec<(OrderId, bool)> = self
            .shop
            .read(move |c| {
                Ok(c.prepare(sql)?.query_map((), |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?)
            })
            .await;
        if all.is_empty() { None } else { Some(all[at % all.len()]) }
    }

    async fn step(&self, here: bool, step: Step) {
        let shop = if here { &self.shop } else { &self.other };
        let (customer, visit) = (&self.budi.customer, &self.ayu.visit);
        let known = |id: OrderId, crypto: bool| {
            let till: &blance_testkit::pay::Till = if crypto { &shop.tills.oxapay } else { &shop.tills.tripay };
            till.deals().iter().any(|deal| deal.order == id.as_str()).then_some(till)
        };
        let name = |crypto: bool| if crypto { "oxapay" } else { "tripay" };
        match step {
            Step::Start { crypto: false } => drop(shop.start(&self.budi, bank(100_000)).await),
            Step::Start { crypto: true } => {
                drop(shop.pay.start(customer, crate::common::crypto(100_000), &crate::common::from("SG")).await);
            }
            Step::Provider { order, state, callbacks } => {
                let Some((id, crypto)) = self.order(order).await else { return };
                let Some(till) = known(id, crypto) else { return };
                till.set(id.as_str(), state);
                let callback = till.callback(id.as_str()).to(&shop.webhook(name(crypto)));
                assert!(callback.send_at_once(callbacks).await.iter().all(|r| matches!(r.status, 200 | 500)));
            }
            Step::Lie { order } => {
                let Some((id, crypto)) = self.order(order).await else { return };
                let Some(till) = known(id, crypto) else { return };
                shop.notify(till.callback(id.as_str()).state(PayState::Paid).amount(1), name(crypto)).await;
            }
            Step::Fault { create, lost } => {
                let at = if create { Operation::Create } else { Operation::Read };
                shop.tills.tripay.fault(at, if lost { Fault::LoseAnswer } else { Fault::Status(500, String::new()) });
            }
            Step::Receives { order, share } => {
                if let Some((id, true)) = self.order(order).await
                    && known(id, true).is_some()
                {
                    shop.tills.oxapay.receives(id.as_str(), share);
                }
            }
            Step::Poll => drop(shop.pay.poll_due().await),
            Step::Later { minutes } => drop(shop.later(Duration::from_secs(minutes * 60))),
            Step::Cancel { order } => {
                let Some((id, _)) = self.order(order).await else { return };
                drop(shop.pay.cancel(customer, id).await);
            }
            Step::Look { order } => {
                let Some((id, _)) = self.order(order).await else { return };
                shop.pay.view(customer, id, true).await.unwrap();
            }
            Step::Decide { order, decision } => {
                let Some((id, _)) = self.order(order).await else { return };
                let arrived = shop.pay.file(id, visit).await.unwrap().order.arrived().unwrap_or(1);
                let decision =
                    [Decision::Whole, Decision::Arrived { rupiah: arrived }, Decision::Close { linked: None }]
                        [decision];
                drop(shop.pay.decide(id, decision, "random", visit, Some(self.ayu.step_up()), &form()).await);
            }
            Step::Reverse { order, rupiah } => {
                let Some((id, _)) = self.order(order).await else { return };
                let seen = shop.pay.file(id, visit).await.unwrap().order.taken_back;
                let amount = Micros::rupiah(rupiah);
                drop(shop.pay.reverse(id, amount, seen, "random", visit, self.ayu.step_up(), &form()).await);
            }
            Step::Clear { order } => {
                let Some((id, _)) = self.order(order).await else { return };
                drop(shop.pay.clear_alert(id, "random", visit).await);
            }
            Step::Ask { order } => {
                let Some((id, _)) = self.order(order).await else { return };
                assert_ne!(shop.pay.recheck(id, visit).await.unwrap(), Outcome::NotConnected);
            }
        }
    }

    /// When the providers answer again, no signed message is forgotten.
    async fn end(&self) {
        self.shop.tills.tripay.heal();
        self.shop.tills.oxapay.heal();
        for _ in 0..3 {
            self.shop.later(Duration::from_secs(3_600));
            assert_eq!(self.shop.pay.poll_due().await.error, None);
        }
        self.check().await;
        assert_eq!(self.shop.one::<i64>("SELECT count(*) FROM orders WHERE told_at IS NOT NULL").await, 0);
    }

    /// The rules that hold after every step.
    async fn check(&self) {
        self.shop.is_sound().await;
        let trail: Vec<(String, Option<OrderState>, OrderState, String)> = self
            .shop
            .read(|c| {
                let sql = "SELECT order_id, from_state, to_state, actor FROM order_events WHERE to_state IS NOT NULL ORDER BY id";
                let word = |text: String| OrderState::ALL.into_iter().find(|s| s.as_str() == text);
                let mut statement = c.prepare(sql)?;
                let rows = statement.query_map((), |r| {
                    let (from, to): (Option<String>, String) = (r.get(1)?, r.get(2)?);
                    Ok((r.get(0)?, from.and_then(word), word(to).unwrap(), r.get(3)?))
                })?;
                Ok(rows.collect::<Result<_, _>>()?)
            })
            .await;
        for (order, from, to, actor) in &trail {
            let by = if actor.starts_with("operator:") { By::Operator } else { By::Itself };
            assert!(from.is_none_or(|from| may_move(from, *to, by)), "{order}: {from:?} -> {to:?} by {actor}");
        }
        let credits = trail.iter().filter(|e| e.2 == OrderState::Credited).count();
        let sql = "SELECT count(*) FROM ledger WHERE kind = 'topup'";
        assert_eq!(self.shop.one::<i64>(sql).await, i64::try_from(credits).unwrap(), "one row for each credit");
        // Whoever has credit without an operator's hand was confirmed by the provider with the whole amount.
        let sql = "SELECT count(*) FROM ledger l JOIN orders o ON o.id = l.ref
                   WHERE l.actor LIKE 'payment:%' AND l.amount <> o.rupiah * 1000000";
        assert_eq!(self.shop.one::<i64>(sql).await, 0);
    }
}

#[test]
fn any_order_of_events_leaves_the_ledger_right_and_credits_once() {
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().unwrap();
    let cases = std::env::var("PAY_RANDOM_CASES").ok().and_then(|n| n.parse().ok()).unwrap_or(40);
    let mut runner =
        TestRunner::new(Config { cases, max_shrink_iters: 60, failure_persistence: None, ..Config::default() });
    let result = runner.run(&steps(), |steps| {
        runtime.block_on(async {
            let shop = Shop::new().await;
            shop.set("pay.open_orders", serde_json::json!(50)).await;
            let run = Run {
                other: shop.second().await,
                budi: shop.customer("budi").await,
                ayu: shop.operator("ayu", Role::Owner).await,
                shop,
            };
            for (here, step) in steps {
                run.step(here, step).await;
                run.check().await;
            }
            run.end().await;
        });
        Ok(())
    });
    if let Err(error) = result {
        panic!("{error}");
    }
}
