use std::time::Duration;

use blance_common::{Ms, OrderId};
use blance_shapes::Notice;
use blance_testkit::{Fault, Gate, TelegramTrouble, eventually};
use serde_json::json;

use crate::world::{GROUP, ME, RP, SOON, World, button, quick, sees};

fn review(number: i64) -> Notice {
    Notice::OrderReview {
        order_id: OrderId::new(Ms::new(1_798_009_200_000 + number)),
        amount_idr: 100_000,
        provider: "Tripay".into(),
        reason: "amount differs".into(),
    }
}

#[tokio::test]
async fn an_alert_comes_at_once_and_more_of_its_kind_come_as_one() {
    let world = World::open().await;
    let ops = world.telegram.ops();
    world.alert(review(0), "o0".into()).await;
    let first = sees(ops, GROUP, "Payment needs a decision: ").await;
    assert!(first["text"].as_str().unwrap().contains("Decide: https://ops.example.ts.net:8443/money/"));
    assert_eq!(first["entities"][0]["type"], "bold");
    for number in 1..=3 {
        world.alert(review(number), format!("o{number}")).await;
    }
    world.alert(Notice::ProviderBack { provider: "Anthropic".into(), minutes: 11 }, "back".into()).await;
    let back = sees(ops, GROUP, "Anthropic works again after 11 minutes.").await;
    assert!(back["reply_markup"].is_null(), "good news needs no button");
    let merged = sees(ops, GROUP, "3 payments need a decision").await;
    assert_eq!(merged["text"].as_str().unwrap().matches("https://ops.example.ts.net:8443/money/").count(), 3);
    world.outbox("telegram_ops", "sent", 5).await;
    assert_eq!(ops.chat(GROUP).len(), 3);
    world.end().await;
}

#[tokio::test]
async fn an_alert_can_be_seen_and_muted_for_four_hours() {
    let world = World::open().await;
    let ops = world.telegram.ops();
    let failing =
        |failed| Notice::ProviderFailing { provider: "Anthropic".into(), failed, requests: 42, mostly: "529".into() };
    world.alert(failing(18), "f1".into()).await;
    let told = sees(ops, GROUP, "18 of 42 requests failed in 5 minutes, mostly 529.").await;
    ops.push(json!({"callback_query": {"id": "p1", "from": {"id": 5, "first_name": "Budi"}, "data": button(&told, "Mute"), "message": told}}));
    let muted = sees(ops, GROUP, "Muted until 18:00 WIB by Budi: provider failing").await;
    assert_eq!(muted["entities"], told["entities"], "the title stays bold");

    world.db.later(Duration::from_secs(600));
    world.alert(failing(19), "f2".into()).await;
    world.outbox("telegram_ops", "sent", 2).await;
    world
        .alert(
            Notice::SwitchSet { scope: "all".into(), target: String::new(), by: "ana".into(), reason: "test".into() },
            "s".into(),
        )
        .await;
    sees(ops, GROUP, "Switch set: all").await;
    assert_eq!(ops.chat(GROUP).len(), 2, "the muted one was left out");

    world.db.later(Duration::from_secs(4 * 3_600));
    world.alert(Notice::TestMail { by: "ana".into() }, "t".into()).await;
    sees(ops, GROUP, "No longer muted: provider failing. Meanwhile 1 message was not shown.").await;

    ops.push(json!({"callback_query": {"id": "p2", "from": {"id": 5, "first_name": "Budi"}, "data": button(&muted, "Unmute"), "message": muted}}));
    let loud = sees(ops, GROUP, "Unmuted by Budi, 18:10 WIB. Left out meanwhile: 0").await;
    ops.push(json!({"callback_query": {"id": "p3", "from": {"id": 6, "first_name": "Ana"}, "data": button(&loud, "Seen"), "message": loud}}));
    let seen = sees(ops, GROUP, "Seen by Ana, 18:10 WIB").await;
    assert!(seen["reply_markup"].is_null());
    world.end().await;
}

#[tokio::test]
async fn other_chats_of_the_operators_bot_get_no_word() {
    let world = World::open().await;
    let ops = world.telegram.ops();
    ops.knows(-9);
    ops.knows(ME);
    ops.user_says(ME, "/start");
    let foreign = json!({"message_id": 1, "chat": {"id": -9, "type": "group"}, "text": "x"});
    ops.push(
        json!({"callback_query": {"id": "p", "from": {"id": 5}, "data": "mute:order_review", "message": foreign}}),
    );
    ops.push(json!({"my_chat_member": {"chat": {"id": -9, "type": "group"}, "from": {"id": 5}, "new_chat_member": {"status": "member"}}}));
    let left = ops.wait_for("leaveChat", 1).await;
    assert_eq!(left.body["chat_id"], -9);
    world.alert(review(0), "o".into()).await;
    sees(ops, GROUP, "Payment needs a decision").await;
    assert!(ops.chat(-9).is_empty() && ops.chat(ME).is_empty() && ops.calls("answerCallbackQuery").is_empty());
    world.end().await;
}

#[tokio::test]
async fn alerts_stay_in_the_outbox_while_the_group_cannot_be_reached() {
    let world = World::open().await;
    let ops = world.telegram.ops();
    ops.user_blocks(GROUP);
    world.alert(Notice::LossHigh { amount_idr_micro: RP(5_000) }, "loss".into()).await;
    let refused =
        "SELECT count(*) FROM outbox WHERE channel = 'telegram_ops' AND state = 'queued' AND reply IS NOT NULL";
    eventually(SOON, async || world.db.one::<i64>(refused).await == 1).await;
    ops.user_unblocks(GROUP);
    world.db.later(Duration::from_secs(31));
    sees(ops, GROUP, "Rp 5.000 not charged to customers today").await;
    eventually(SOON, async || world.db.one::<i64>("SELECT count(*) FROM outbox WHERE state = 'sent'").await == 1).await;
    world.end().await;
}

#[tokio::test]
async fn an_alert_comes_within_minutes_after_a_long_outage() {
    let world = World::open().await;
    let ops = world.telegram.ops();
    ops.user_blocks(GROUP);
    world.alert(review(0), "o".into()).await;
    let tried = async |tries: i64| {
        let sql = format!("SELECT count(*) FROM outbox WHERE state = 'queued' AND tries = {tries}");
        eventually(SOON, async || world.db.one::<i64>(sql.clone()).await == 1).await;
    };
    for tries in 1..=8 {
        tried(tries).await;
        world.db.later(Duration::from_secs(301));
    }
    tried(9).await;
    ops.user_unblocks(GROUP);
    world.db.later(Duration::from_secs(301));
    sees(ops, GROUP, "Payment needs a decision").await;
    world.end().await;
}

#[tokio::test]
async fn an_alert_that_is_lent_again_while_it_waits_is_told_once() {
    let times = blance_bot::Times { merge: Duration::from_secs(1), ..quick() };
    let world = World::with(false, times).await;
    let ops = world.telegram.ops();
    let sign_in = |name: &str| Notice::OperatorSignedIn { name: name.into(), place: "Jakarta".into() };
    world.alert(sign_in("ana"), "a".into()).await;
    sees(ops, GROUP, "ana signed in").await;
    world.alert(sign_in("budi"), "b".into()).await;
    let lent = "SELECT count(*) FROM outbox WHERE state = 'sending'";
    eventually(SOON, async || world.db.one::<i64>(lent).await == 1).await;
    // Another alert is held up by Telegram for longer than the loan of 60 seconds.
    let gate = Gate::new();
    ops.trouble("sendMessage", TelegramTrouble::Net(Fault::Hold(gate.clone())));
    world.alert(Notice::TestMail { by: "ana".into() }, "t".into()).await;
    gate.reached().await;
    world.db.later(Duration::from_secs(61));
    gate.open();
    let told = sees(ops, GROUP, "budi signed in").await;
    assert!(told["text"].as_str().unwrap().starts_with("budi signed in to the console\n"), "{told}");
    world.outbox("telegram_ops", "sent", 3).await;
    assert_eq!(ops.chat(GROUP).len(), 3);
    world.end().await;
}
