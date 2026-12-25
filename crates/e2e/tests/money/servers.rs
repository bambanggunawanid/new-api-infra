//! Two servers on one database under mixed load, with a crash and a deploy in the middle (E06).
//!
//! The usual run takes a quarter of a minute of load. `E06_SECONDS=600` is the long one.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use blance_e2e::{Caller, Person, Plan, Slot, Stack, chat, messages, streamed, with};
use blance_money::Micros;
use blance_shapes::CapPeriod;
use blance_store::ledger;
use blance_testkit::{Answer, ApiError, TestKey, eventually};
use serde_json::json;

use crate::{MESSAGES, RP};

/// Numbers that look random and are the same in every run.
#[derive(Clone)]
struct Dice(u64);

impl Dice {
    fn below(&mut self, most: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % most
    }
}

/// What the customers saw.
#[derive(Default)]
struct Seen {
    whole: AtomicU64,
    refused: AtomicU64,
    failed: AtomicU64,
    left: AtomicU64,
    /// Nobody was there, or the connection broke: only while a server was killed or changed.
    broken: AtomicU64,
}

/// One program of a customer. It asks again and again, at one server or the other, and sometimes does not wait for the end.
async fn asks(callers: [Caller; 2], mut dice: Dice, seen: Arc<Seen>, end: Instant, stopped: Arc<[AtomicBool; 2]>) {
    while Instant::now() < end {
        let at = usize::try_from(dice.below(2)).unwrap();
        let caller = &callers[if stopped[at].load(Ordering::SeqCst) { 1 - at } else { at }];
        let limit = 50 + dice.below(2_000);
        let (path, body) = match dice.below(4) {
            0 => ("/v1/chat/completions", with(chat("halo"), "max_completion_tokens", limit)),
            _ => (MESSAGES, with(messages("halo"), "max_tokens", limit)),
        };
        let body = if dice.below(3) == 0 { body } else { streamed(body) };
        let sent = caller.post(path, &body).send();
        let patience =
            if dice.below(10) == 0 { Duration::from_millis(dice.below(15)) } else { Duration::from_secs(60) };
        let mut answer = match tokio::time::timeout(patience, sent).await {
            Err(_) => {
                seen.left.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            Ok(Err(_)) => {
                seen.broken.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            Ok(Ok(answer)) => answer,
        };
        let counted = match answer.status().as_u16() {
            200 => &seen.whole,
            402 | 429 => &seen.refused,
            400 | 503 | 529 => &seen.failed,
            other => panic!("{other}: {}", answer.text().await.unwrap()),
        };
        let leaves_after = if dice.below(8) == 0 { dice.below(6) } else { u64::MAX };
        for piece in 0.. {
            if piece == leaves_after {
                seen.left.fetch_add(1, Ordering::Relaxed);
                break;
            }
            match answer.chunk().await {
                Ok(Some(_)) => {}
                Ok(None) => {
                    counted.fetch_add(1, Ordering::Relaxed);
                    break;
                }
                Err(_) => {
                    seen.broken.fetch_add(1, Ordering::Relaxed);
                    break;
                }
            }
        }
    }
}

/// What can happen to an answer.
fn any_answer(number: u64) -> Answer {
    let mut dice = Dice(number.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    dice.below(2);
    let long = Answer::long(usize::try_from(1 + dice.below(120)).unwrap()).gap(Duration::from_millis(dice.below(4)));
    match dice.below(20) {
        0 => Answer::error(ApiError::internal()),
        1 => Answer::error(ApiError::invalid("messages: something is wrong")),
        2 => long.cut_after(4),
        3 => long.error_after(6, ApiError::internal()),
        4 => long.without_final_usage(),
        5 => long.think(40),
        6 => long.status_after(Duration::from_millis(30)),
        _ => long,
    }
}

/// Caps go up and down, and credit comes, while all of this runs.
async fn changes(stack: &Stack, people: &[(Person, TestKey)], end: Instant) {
    let mut dice = Dice(77);
    while Instant::now() < end {
        let (person, key) = &people[usize::try_from(dice.below(people.len() as u64)).unwrap()];
        let (row, user) = (key.row, person.buyer.user);
        if dice.below(4) == 0 {
            stack.db.credit(user, RP(1 + i64::try_from(dice.below(30_000)).unwrap())).await;
        } else {
            let more = RP(i64::try_from(dice.below(20_000)).unwrap());
            let change = move |tx: &blance_store::Tx| {
                let now = ledger::key_money(tx, row, tx.now())?;
                ledger::set_cap(tx, row, Micros::new(now.spent.get() + more.get() + 1), CapPeriod::Total, tx.now())
            };
            stack.db.write(change).await;
        }
        stack.db.is_sound().await;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e06_two_servers_under_mixed_load_with_a_crash_and_a_deploy_close_every_hold_once() {
    let long = std::env::var("E06_SECONDS").ok().and_then(|text| text.parse().ok());
    let time = Duration::from_secs(long.unwrap_or(15));
    let stack = Plan::default().prepare().await;
    for (name, value) in [("limits.per_minute", 1_000_000), ("limits.running", 1_000)] {
        stack.set(name, json!(value)).await;
    }
    // Every hold that is taken away, and by whom.
    stack.db.sql("CREATE TABLE closed (request_id INTEGER NOT NULL, state TEXT NOT NULL)").await;
    stack
        .db
        .sql(
            "CREATE TRIGGER closes AFTER DELETE ON holds BEGIN INSERT INTO closed SELECT id, state FROM requests
             WHERE id = old.request_id; END",
        )
        .await;
    stack.start_again(Slot::Blue).await;
    stack.start_in(Slot::Green).await;
    let number = AtomicU64::new(1);
    stack
        .outside
        .model
        .when(move |ask| ask.endpoint.generates().then(|| any_answer(number.fetch_add(1, Ordering::Relaxed))));

    let (seen, stopped, begin) = (Arc::<Seen>::default(), Arc::<[AtomicBool; 2]>::default(), Instant::now());
    let end = begin + time;
    let mut people = Vec::new();
    for name in ["ayu", "budi", "citra", "dewi", "eko", "fitri"] {
        let person = stack.customer_with_credit(name, 40_000).await;
        let key = stack.db.key_with(&person.buyer, |key| key.cap = RP(20_000)).await;
        people.push((person, key));
    }
    let start = |seed: u64, end: Instant, stopped: &Arc<[AtomicBool; 2]>| {
        let mut tasks = Vec::new();
        for (at, (_, key)) in people.iter().enumerate() {
            for program in 0..3 {
                let callers = [Slot::Blue, Slot::Green].map(|slot| stack.caller_at(slot, key));
                let dice = Dice(seed + at as u64 * 100 + program);
                tasks.push(tokio::spawn(asks(callers, dice, seen.clone(), end, stopped.clone())));
            }
        }
        tasks
    };
    let first = start(1, begin + time / 2, &stopped);
    let play = async {
        // The green one is killed in the middle of its answers, and another one takes its place on another port.
        eventually(time, || async { begin.elapsed() > time / 4 }).await;
        stack.kill9(Slot::Green).await;
        stopped[1].store(true, Ordering::SeqCst);
        stack.start_in(Slot::Green).await;
        let gone = Arc::<[AtomicBool; 2]>::default();
        let second = start(1_000_000, end, &gone);
        // A deploy: customers and jobs go to the green one, and the blue one ends what runs there.
        eventually(time, || async { begin.elapsed() > time * 3 / 4 }).await;
        stack.switch_to(Slot::Green).await;
        gone[0].store(true, Ordering::SeqCst);
        assert_eq!(stack.stop(Slot::Blue).await.code(), Some(0));
        second
    };
    let (second, ()) = tokio::join!(play, changes(&stack, &people, end));
    for task in first.into_iter().chain(second) {
        task.await.unwrap();
    }
    let load = begin.elapsed();

    // The holds of the killed server are given back after 45 seconds without a sign of life.
    let open = || async { stack.db.one::<i64>("SELECT count(*) FROM holds").await == 0 };
    eventually(Duration::from_secs(90), open).await;
    stack.is_clean().await;
    let count = async |sql: &'static str| stack.db.one::<i64>(sql).await;
    let requests = count("SELECT count(*) FROM requests").await;
    assert_eq!(count("SELECT count(*) FROM closed").await, requests, "every hold was closed");
    assert_eq!(count("SELECT count(DISTINCT request_id) FROM closed").await, requests, "and none of them twice");
    assert_eq!(count("SELECT count(*) FROM requests WHERE absorbed > 0").await, 0);
    assert_eq!(count("SELECT count(*) FROM wallets WHERE balance < 0 OR held <> 0").await, 0);
    assert_eq!(count("SELECT count(*) FROM requests WHERE cost > hold_last").await, 0);
    // Nobody took a living server for a dead one, forgot a hold, or charged more than was held.
    let odd: Vec<_> = stack
        .log_text()
        .lines()
        .filter(|line| line.contains("something that should not happen"))
        .map(str::to_owned)
        .collect();
    assert!(odd.is_empty(), "{odd:#?}");
    let states =
        "SELECT group_concat(state || ' ' || n, ', ') FROM (SELECT state, count(*) n FROM requests GROUP BY state)";
    let of = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
    println!(
        "{load:.0?} of load: {requests} requests reserved ({}); customers saw {} whole answers, {} refusals, {} errors, left \
         {} times, {} broken connections",
        stack.db.one::<String>(states).await,
        of(&seen.whole),
        of(&seen.refused),
        of(&seen.failed),
        of(&seen.left),
        of(&seen.broken),
    );
    let ok = count("SELECT count(*) FROM requests WHERE state = 'ok'").await;
    assert!(ok > 50, "the load was no load: {ok}");
    assert!(of(&seen.refused) > 0, "credit was never short");
    assert!(count("SELECT count(*) FROM requests WHERE state = 'left'").await > 0);
}
