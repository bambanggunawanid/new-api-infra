//! Notices for Telegram: taken for 60 seconds, confirmed, never lost and never sent twice (E39).

use std::time::Duration;

use blance_common::UserId;
use blance_shapes::{Code, Notice, Outgoing, Page, Ready};
use blance_store::outbox::{self, To};
use blance_testkit::Buyer;
use reqwest::Method;
use serde_json::json;

use crate::bot::linked;
use crate::world::{RP, World, typed};

const OUTBOX: &str = "/internal/telegram/outbox";

async fn low(world: &World, user: UserId, dedupe: &'static str) {
    let notice = Notice::LowBalance { balance_idr_micro: RP(18_400) };
    world.db.write(move |tx| outbox::push(tx, To::Customer(user), &notice, dedupe)).await;
}

async fn take(world: &World, query: &str) -> Vec<Outgoing> {
    typed::<Page<Outgoing>>(&world.bot(Method::GET, &format!("{OUTBOX}?{query}"), None).await).data
}

/// A linked customer whose message about the new link was delivered already.
async fn ready() -> (World, Buyer) {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    linked(&world, &budi, 77).await;
    world.db.sql("DELETE FROM outbox").await;
    (world, budi)
}

async fn state(world: &World) -> String {
    world.db.one("SELECT state FROM outbox WHERE channel = 'telegram' ORDER BY id DESC LIMIT 1").await
}

#[tokio::test]
async fn e39_each_notice_comes_once_and_again_only_when_the_bot_was_lost() {
    let (world, budi) = ready().await;
    low(&world, budi.user, "a").await;
    let taken = take(&world, "bot=customer").await;
    assert_eq!((taken[0].telegram_user_id, taken[0].language.as_str()), (Some(77), "id"));
    assert!(matches!(taken[0].notice, Notice::LowBalance { .. }));
    assert!(take(&world, "bot=customer").await.is_empty(), "it is leased");
    world.db.later(Duration::from_secs(61));
    let again = take(&world, "bot=customer").await;
    assert_eq!(again[0].id, taken[0].id, "nobody has confirmed it");
    let ack = json!({"done": [taken[0].id]});
    for _ in 0..2 {
        assert_eq!(world.bot(Method::POST, &format!("{OUTBOX}/ack"), Some(&ack)).await.status, 204);
    }
    world.db.later(Duration::from_secs(61));
    assert!(take(&world, "bot=customer").await.is_empty());
    assert_eq!(state(&world).await, "sent");
    // A mail is none of the bot's business.
    let mail: String = world.db.one("SELECT public_id FROM outbox WHERE channel = 'email'").await;
    world.bot(Method::POST, &format!("{OUTBOX}/ack"), Some(&json!({"done": [mail]}))).await;
    assert_eq!(world.db.one::<String>("SELECT state FROM outbox WHERE channel = 'email'").await, "queued");
}

#[tokio::test]
async fn e39_somebody_who_blocked_the_bot_hears_nothing_until_they_come_back() {
    let (world, budi) = ready().await;
    low(&world, budi.user, "a").await;
    let taken = take(&world, "bot=customer").await;
    world.bot(Method::POST, &format!("{OUTBOX}/ack"), Some(&json!({"gone": [taken[0].id]}))).await;
    low(&world, budi.user, "b").await;
    assert!(take(&world, "bot=customer").await.is_empty());
    assert_eq!(world.bot(Method::POST, "/internal/telegram/users/77/back", None).await.status, 204);
    low(&world, budi.user, "c").await;
    let taken = take(&world, "bot=customer").await;
    assert_eq!(taken.len(), 1);
    // Telegram was busy: it comes again after a pause.
    world.bot(Method::POST, &format!("{OUTBOX}/ack"), Some(&json!({"later": [taken[0].id]}))).await;
    assert_eq!(state(&world).await, "queued");
    assert!(take(&world, "bot=customer").await.is_empty());
    world.db.later(Duration::from_secs(31));
    assert_eq!(take(&world, "bot=customer").await.len(), 1);
}

#[tokio::test]
async fn a_notice_does_not_follow_a_person_to_another_account() {
    let (world, budi) = ready().await;
    low(&world, budi.user, "a").await;
    let dewi = world.buyer("dewi").await;
    linked(&world, &dewi, 77).await;
    world.db.sql(format!("DELETE FROM outbox WHERE user_id = {}", dewi.user.0)).await;
    assert!(take(&world, "bot=customer").await.is_empty());
    let left = "SELECT count(*) FROM outbox WHERE channel = 'telegram' AND facts_enc IS NOT NULL";
    assert_eq!(world.db.one::<i64>(left).await, 0);
}

#[tokio::test]
async fn the_bot_waits_for_the_next_notice_and_each_bot_gets_its_own() {
    let (world, budi) = ready().await;
    let (taken, ()) = tokio::join!(take(&world, "bot=customer&wait=25"), async {
        // The question is under way before the notice exists, or right after: both must find it.
        tokio::task::yield_now().await;
        low(&world, budi.user, "a").await;
    });
    assert_eq!(taken.len(), 1);
    world.db.write(|tx| outbox::push(tx, To::Operators, &Notice::LowBalance { balance_idr_micro: RP(1) }, "x")).await;
    let house = take(&world, "bot=ops&limit=5").await;
    assert_eq!((house.len(), house[0].telegram_user_id), (1, None));
    for (query, field) in [("", "bot"), ("?bot=x", "bot"), ("?bot=ops&wait=26", "wait"), ("?bot=ops&limit=0", "limit")]
    {
        let refused = world.bot(Method::GET, &format!("{OUTBOX}{query}"), None).await;
        refused.is(Code::InvalidRequest);
        assert_eq!(refused.param(), field);
    }
    let many = json!({"done": vec![house[0].id; 501]});
    world.bot(Method::POST, &format!("{OUTBOX}/ack"), Some(&many)).await.is(Code::InvalidRequest);
}

#[tokio::test]
async fn server_4_after_a_deploy_the_old_server_sends_the_bot_away() {
    let (world, _) = ready().await;
    let is_ready = async || typed::<Ready>(&world.bot(Method::GET, "/internal/ready", None).await).active;
    assert!(is_ready().await);
    let newer = world.db.second();
    let give = async {
        let instance = newer.store.instance().to_owned();
        newer.write(move |tx| blance_store::leases::make_active(tx, &instance)).await;
    };
    // The bot was waiting here for a notice.
    let path = format!("{OUTBOX}?bot=customer&wait=25");
    let ((), waiting) = tokio::join!(give, world.bot(Method::GET, &path, None));
    waiting.is(Code::Busy);
    assert_eq!(waiting.header("retry-after"), "1");
    assert!(!is_ready().await);
    world.bot(Method::GET, "/internal/telegram/users/77/balance", None).await.is(Code::Busy);
}
