use std::sync::atomic::Ordering;
use std::time::Duration;

use blance_common::Ms;
use blance_shapes::{CapPeriod, Notice};
use blance_testkit::{Fault, Gate, TelegramTrouble, eventually};

use crate::world::{self, ME, RP, SOON, World, quick};

const LOW: Notice = Notice::LowBalance { balance_idr_micro: RP_18_400 };
const RP_18_400: blance_money::Micros = blance_money::Micros::new(18_400_000_000);

#[tokio::test]
async fn e39_every_notice_comes_once_even_when_its_confirmation_is_lost() {
    let world = World::open().await;
    world.link().await;
    world.servers[0].0.lost_acks.store(2, Ordering::SeqCst);
    world.notify(LOW, "low").await;
    let told = world.hears("Your balance is Rp 18.400. Requests stop when it can no longer cover them.").await;
    assert!(told["disable_notification"].is_null());
    world.outbox("telegram", "sent", 1).await;
    // The loan of 60 seconds has ended while nobody confirmed: the server gives it out again.
    world
        .db
        .sql("UPDATE outbox SET state = 'sending', next_at = 0, facts_enc = facts_enc WHERE channel = 'telegram'")
        .await;
    world
        .notify(
            Notice::KeyAtCap {
                key_id: world.key.id,
                key_name: "Production".into(),
                cap_idr_micro: RP(100_000),
                cap_period: CapPeriod::Total,
            },
            "cap",
        )
        .await;
    world.hears("The key \"Production\" has reached its Rp 100.000 cap and stopped.").await;
    assert_eq!(world.texts().len(), 2);
    world.end().await;
}

#[tokio::test]
async fn a_loan_that_ended_before_the_confirmation_does_not_repeat_the_notice() {
    let world = World::open().await;
    world.link().await;
    // Every confirmation is lost for a while; meanwhile the clock passes the end of the loan.
    world.servers[0].0.lost_acks.store(1, Ordering::SeqCst);
    world.notify(LOW, "low").await;
    world.hears("Your balance is Rp 18.400.").await;
    world.db.later(Duration::from_secs(61));
    world.outbox("telegram", "sent", 1).await;
    assert_eq!(world.telegram.calls("sendMessage").len(), 1);
    world.end().await;
}

#[tokio::test]
async fn e39_at_night_notices_come_without_a_sound() {
    let world = World::open().await;
    world.link_in(ME, "id").await;
    world.db.clock.set(Ms::parse("2026-12-23T22:30:00+07:00").unwrap());
    world.notify(LOW, "low").await;
    world.hears("Saldomu Rp 18.400.").await;
    assert_eq!(world.telegram.calls("sendMessage")[0].body["disable_notification"], true);
    world.db.clock.set(Ms::parse("2026-12-24T07:00:00+07:00").unwrap());
    world.notify(LOW, "low again").await;
    let second = world.telegram.wait_for("sendMessage", 2).await;
    assert!(second.body.get("disable_notification").is_none());
    world.end().await;
}

#[tokio::test]
async fn a_new_sign_in_is_told_in_the_time_of_the_account() {
    let world = World::open().await;
    world.link().await;
    world.db.sql(format!("UPDATE users SET time_zone = 'Asia/Makassar' WHERE id = {}", world.buyer.user.0)).await;
    let at = Ms::parse("2026-12-23T07:32:00Z").unwrap();
    world
        .notify(
            Notice::NewSignIn { at, place: "Jakarta, Indonesia".into(), browser: "Firefox on Windows".into() },
            "new",
        )
        .await;
    let told = world.hears("Somebody signed in to your account").await;
    assert!(
        told["text"]
            .as_str()
            .unwrap()
            .contains("When: 23 Dec 2026, 15:32 WITA\nWhere: Jakarta, Indonesia\nBrowser: Firefox on Windows"),
        "{told}"
    );
    world.end().await;
}

#[tokio::test]
async fn whoever_blocks_the_bot_gets_nothing_more_until_they_come_back() {
    let world = World::open().await;
    world.link().await;
    world.telegram.user_blocks(ME);
    world.notify(LOW, "low").await;
    world.outbox("telegram", "failed", 1).await;
    let blocked = "SELECT blocked_at IS NOT NULL FROM telegram_links";
    assert!(world.db.one::<bool>(blocked).await);
    world.notify(LOW, "second").await;
    assert_eq!(world.db.one::<i64>("SELECT count(*) FROM outbox WHERE channel = 'telegram'").await, 1);
    world.telegram.user_unblocks(ME);
    eventually(SOON, async || !world.db.one::<bool>(blocked).await).await;
    world.notify(LOW, "third").await;
    world.hears("Your balance is Rp 18.400.").await;
    world.end().await;
}

#[tokio::test]
async fn what_telegram_does_not_take_comes_later() {
    let world = World::open().await;
    world.link().await;
    world.telegram.trouble("sendMessage", TelegramTrouble::Net(Fault::Status(502, String::new())));
    world.notify(LOW, "low").await;
    let refused = "SELECT count(*) FROM outbox WHERE channel = 'telegram' AND state = 'queued' AND reply IS NOT NULL";
    eventually(SOON, async || world.db.one::<i64>(refused).await == 1).await;
    world.db.later(Duration::from_secs(31));
    world.hears("Your balance is Rp 18.400.").await;
    world.outbox("telegram", "sent", 1).await;
    // A short "not now" is waited out.
    world.telegram.trouble("sendMessage", TelegramTrouble::TooMany(1));
    world.notify(LOW, "again").await;
    world.outbox("telegram", "sent", 2).await;
    world.end().await;
}

#[tokio::test]
async fn whoever_uses_the_bot_gets_notices_also_when_their_coming_back_was_missed() {
    let world = World::open().await;
    world.link().await;
    world.telegram.user_blocks(ME);
    world.notify(LOW, "low").await;
    world.outbox("telegram", "failed", 1).await;
    // The person lets the bot write again while the server is away, and the bot ends before it could tell.
    world.servers[0].0.active.store(false, Ordering::SeqCst);
    world.telegram.user_unblocks(ME);
    eventually(SOON, async || world::log().contains("nobody heard that somebody is back")).await;
    world.stop.now();
    assert!(world.stop.wait(SOON).await);
    world.servers[0].0.active.store(true, Ordering::SeqCst);
    let blocked = "SELECT blocked_at IS NOT NULL FROM telegram_links";
    assert!(world.db.one::<bool>(blocked).await);
    let next = blance_common::Stop::new();
    world.start(&next, false, quick());
    world.ask("/usage", "Last 7 days").await;
    eventually(SOON, async || !world.db.one::<bool>(blocked).await).await;
    let at = Ms::new(1_798_009_200_000);
    world.notify(Notice::NewSignIn { at, place: "X".into(), browser: "Y".into() }, "sign-in").await;
    world.hears("Somebody signed in").await;
    next.now();
    assert!(next.wait(SOON).await);
    world.end().await;
}

#[tokio::test]
async fn the_server_hears_that_somebody_is_back_as_soon_as_it_answers_again() {
    let world = World::open().await;
    world.link().await;
    world.telegram.user_blocks(ME);
    world.notify(LOW, "low").await;
    world.outbox("telegram", "failed", 1).await;
    world.servers[0].0.active.store(false, Ordering::SeqCst);
    world.telegram.user_unblocks(ME);
    eventually(SOON, async || world::log().contains("nobody heard that somebody is back")).await;
    world.servers[0].0.active.store(true, Ordering::SeqCst);
    let blocked = "SELECT blocked_at IS NOT NULL FROM telegram_links";
    eventually(SOON, async || !world.db.one::<bool>(blocked).await).await;
    world.end().await;
}

#[tokio::test]
async fn a_refusal_for_one_person_is_known_while_another_is_still_slow() {
    let world = World::open().await;
    world.link_in(ME + 1, "en").await;
    world.link().await;
    world.telegram.user_blocks(ME);
    let gate = Gate::new();
    world.telegram.trouble("sendMessage", TelegramTrouble::Net(Fault::Hold(gate.clone())));
    world.notify(LOW, "low").await;
    gate.reached().await;
    world.outbox("telegram", "failed", 1).await;
    world.telegram.user_unblocks(ME);
    let blocked = "SELECT count(*) FROM telegram_links WHERE blocked_at IS NOT NULL";
    eventually(SOON, async || world.db.one::<i64>(blocked).await == 0).await;
    gate.open();
    world.outbox("telegram", "sent", 1).await;
    assert_eq!(world.db.one::<i64>(blocked).await, 0, "the old word does not come after the new one");
    world.end().await;
}

#[tokio::test]
async fn a_notice_that_waited_is_silent_when_it_comes_at_night() {
    let world = World::open().await;
    world.link().await;
    world.db.clock.set(Ms::parse("2026-12-23T21:59:50+07:00").unwrap());
    world.telegram.trouble("sendMessage", TelegramTrouble::Net(Fault::Status(502, String::new())));
    world.notify(LOW, "low").await;
    let refused = "SELECT count(*) FROM outbox WHERE channel = 'telegram' AND state = 'queued' AND reply IS NOT NULL";
    eventually(SOON, async || world.db.one::<i64>(refused).await == 1).await;
    world.db.clock.set(Ms::parse("2026-12-24T03:00:00+07:00").unwrap());
    world.hears("Your balance is").await;
    assert_eq!(world.telegram.calls("sendMessage").pop().unwrap().body["disable_notification"], true);
    world.end().await;
}
