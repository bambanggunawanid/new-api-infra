use blance_shapes::Notice;
use blance_testkit::eventually;

use crate::world::{RP, SOON, World};

#[tokio::test]
async fn a_notice_that_is_switched_off_here_does_not_come_and_mail_stays() {
    let world = World::open().await;
    world.link().await;
    let shown = world.ask("/settings", "Choose which notices come to Telegram.").await;
    world.press(&shown, "Low balance: on");
    let changed = eventually(SOON, async || {
        world
            .telegram
            .chat(crate::world::ME)
            .pop()
            .filter(|message| message["reply_markup"].to_string().contains("Low balance: off"))
    })
    .await;
    let sql = format!("SELECT notices FROM users WHERE id = {}", world.buyer.user.0);
    let notices: serde_json::Value = serde_json::from_str(&world.db.one::<String>(sql).await).unwrap();
    assert_eq!(notices["low_balance"], serde_json::json!({"mail": true, "telegram": false}));
    world.notify(Notice::LowBalance { balance_idr_micro: RP(5) }, "a").await;
    world
        .notify(
            Notice::PaymentCredited {
                order_id: blance_common::OrderId::new(world.db.store.now()),
                amount_idr: 100_000,
                balance_idr_micro: RP(118_400),
            },
            "b",
        )
        .await;
    world.hears("Rp 100.000 was added to your balance. New balance: Rp 118.400.").await;
    assert!(!world.texts().iter().any(|text| text.starts_with("Your balance is")));
    // The button says how it shall be: an old one pressed twice changes nothing twice.
    world.press(&shown, "Low balance: on");
    world.press(&changed, "Low balance: off");
    eventually(SOON, async || {
        world.telegram.chat(crate::world::ME)[0]["reply_markup"].to_string().contains("Low balance: on")
    })
    .await;
    world.end().await;
}

#[tokio::test]
async fn the_language_changes_at_once_and_stays() {
    let world = World::open().await;
    world.link().await;
    let shown = world.ask("/settings", "Choose which notices").await;
    world.press(&shown, "Bahasa Indonesia");
    let changed = world.hears("Pilih pemberitahuan yang masuk ke Telegram.").await;
    assert!(changed["reply_markup"].to_string().contains("✓ Bahasa Indonesia"));
    world.ask("/keys", "Kunci-kuncimu").await;
    world.press(&changed, "English");
    world.hears("Choose which notices").await;
    world.end().await;
}
