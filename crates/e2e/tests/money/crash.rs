//! `kill -9` at the three moments that matter (E07).

use std::time::{Duration, Instant};

use blance_e2e::{PATIENCE, Slot, Stack, Told, messages, streamed};
use blance_money::Micros;
use blance_testkit::{Answer, Gate, eventually};

use crate::{MESSAGES, RP, somebody};

/// What is promised. A dead server is recognised after 45 seconds without a sign of life, and the job looks every 10.
const LONGEST: Duration = Duration::from_secs(60);

#[tokio::test]
async fn e07_after_kill_9_every_hold_comes_back_by_itself_and_nothing_is_charged() {
    let stack = Stack::start().await;
    let caller = stack.caller(&somebody(&stack, "rina", 100_000, 50_000).await);
    let model = &stack.outside.model;
    let send = || tokio::spawn(caller.post(MESSAGES, &streamed(messages("halo"))).send());

    // One is reserved and waits for the provider, one is in the middle of its answer.
    let (reserved, middle) = (Gate::new(), Gate::new());
    model.next(Answer::text("satu dua").status_at(&reserved));
    let first = send();
    reserved.reached().await;
    model.next(Answer::text("satu dua tiga").gate_after(4, &middle));
    let second = send().await.unwrap().unwrap();
    middle.reached().await;
    // The third is complete at the customer, and its settlement cannot be stored: the disk is full.
    stack.db.sql("CREATE TRIGGER full BEFORE DELETE ON holds BEGIN SELECT RAISE(ABORT, 'full'); END").await;
    model.next(Answer::text("satu dua tiga"));
    let third = Told::read(send().await.unwrap().unwrap()).await;
    assert!(third.text.contains("message_stop"), "{}", third.text);
    assert_eq!(stack.db.one::<i64>("SELECT count(*) FROM holds").await, 3);
    let held = stack.db.one::<Micros>("SELECT held FROM wallets").await;
    // The two whose answer has begun hold only what they still can cost.
    assert!(held > RP(1_300) && held == stack.db.one("SELECT sum(amount) FROM holds").await, "{held:?}");

    stack.kill9(Slot::Blue).await;
    let first = first.await.unwrap();
    assert!(first.is_err() || first.unwrap().status() == 503, "nobody takes this for an answer");
    let second = Told::read(second).await;
    assert!(second.broken && !second.text.contains("message_stop"), "nobody takes half an answer for a whole one");
    stack.db.sql("DROP TRIGGER full").await;

    let begin = Instant::now();
    stack.start_again(Slot::Blue).await;
    eventually(LONGEST, || async { stack.db.one::<i64>("SELECT count(*) FROM holds").await == 0 }).await;
    let took = begin.elapsed();
    println!("the holds of the killed server came back {took:.1?} after the start of the next one");
    assert_eq!(stack.db.one::<i64>("SELECT count(*) FROM requests WHERE state = 'lost' AND cost = 0").await, 3);
    let wallet = "SELECT balance || '|' || held FROM wallets";
    assert_eq!(stack.db.one::<String>(wallet).await, "100000000000|0");
    stack.db.is_sound().await;
    // And the shop is open.
    model.reset();
    eventually(PATIENCE, || async { caller.ask(MESSAGES, &messages("halo")).await.status == 200 }).await;
    stack.is_clean().await;
}
