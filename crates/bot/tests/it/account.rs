use blance_testkit::{MockModel, TelegramTrouble, TestDb, eventually};
use serde_json::Value;

use crate::world::{ME, SOON, World, quick};

/// The account of the designs, linked.
async fn sample() -> World {
    let (db, maker) = (TestDb::new(), MockModel::start().await);
    let sample = db.sample().await;
    let world = World::on(db, maker, sample.models[0].clone(), sample.rina, sample.production, false, quick()).await;
    world.link().await;
    world
}

#[tokio::test]
async fn e39_the_balance_comes_as_a_picture_with_the_sentence_under_it() {
    let world = sample().await;
    let told = world.ask("/balance", "Balance: Rp ").await;
    let balance: blance_money::Micros =
        world.db.one(format!("SELECT balance FROM wallets WHERE user_id = {}", world.buyer.user.0)).await;
    let caption = told["caption"].as_str().unwrap();
    assert!(
        caption
            .starts_with(&format!("Balance: {}. Held for running requests: Rp ", blance_money::text::rupiah(balance))),
        "{caption}"
    );
    assert!(caption.ends_with("This bot: Rp 0 of Rp 25.000 used this month."), "{caption}");
    let sent = world.telegram.wait_for("sendPhoto", 1).await;
    assert!(sent.files[0].1.starts_with(b"\x89PNG") && sent.files[0].1.len() > 10_000);

    world.press(&told, "Refresh");
    world.telegram.wait_for("editMessageMedia", 1).await;
    assert_eq!(world.telegram.chat(ME).len(), 1, "the same message, not a second one");
    if let Ok(folder) = std::env::var("LOOK") {
        std::fs::write(format!("{folder}/balance.png"), &sent.files[0].1).unwrap();
    }
    world.end().await;
}

#[tokio::test]
async fn when_telegram_does_not_take_the_picture_the_numbers_come_as_text() {
    let world = World::open().await;
    world.link().await;
    world.telegram.trouble("sendPhoto", TelegramTrouble::Refuse(400, "Bad Request: PHOTO_INVALID_DIMENSIONS".into()));
    let told = world.ask("/balance", "Balance: Rp 1.000.000. Held for running requests: Rp 0.").await;
    assert!(told["caption"].is_null());
    // Without its key the bot still tells the balance.
    world.delete_the_bots_key().await;
    world.ask("/balance", "The key of this bot was deleted.").await;
    world.end().await;
}

#[tokio::test]
async fn usage_says_what_the_website_says() {
    let world = sample().await;
    let told = world.ask("/usage", "Last 7 days: ").await;
    let text = told["text"].as_str().unwrap();
    let who = world.visit().customer;
    let week = world
        .db
        .read(move |c| {
            blance_views::usage(c, &who, blance_views::Period::WEEK, blance_views::GroupBy::Model, None, None)
        })
        .await;
    let (cost, requests) = (week.total.cost_idr_micro, week.total.requests);
    let line = format!(
        "Last 7 days: {}, {}",
        blance_money::text::rupiah(cost),
        blance_money::text::plural(requests, "request", "requests")
    );
    assert!(text.contains(&line), "{line} in {text}");
    assert!(text.contains("\n\nMost this month\nclaude"), "{text}");
    assert_eq!(told["entities"].as_array().map(Vec::len), Some(2));
    world.end().await;
}

#[tokio::test]
async fn every_command_of_the_menu_works_in_both_languages() {
    for (chat, count) in [(false, 7), (true, 9)] {
        let world = World::with(chat, quick()).await;
        let menus = world.telegram.calls("setMyCommands");
        assert_eq!(
            (menus.len(), menus[0].body.get("language_code"), &menus[1].body["language_code"]),
            (2, None, &Value::from("id"))
        );
        let commands: Vec<String> = menus[0].body["commands"]
            .as_array()
            .unwrap()
            .iter()
            .map(|command| command["command"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(commands.len(), count);
        assert_eq!(world.telegram.calls("setMySettings")[0].body["can_join_groups"], false);
        world.link().await;
        world.link_in(ME + 1, "id").await;
        for (number, command) in commands.iter().enumerate() {
            for person in [ME, ME + 1] {
                world.telegram.user_says(person, &format!("/{command}"));
                eventually(SOON, async || world.telegram.chat(person).len() == number + 1).await;
            }
        }
        let pairs: Vec<_> = world.texts().into_iter().zip(crate::world::texts(&world.telegram, ME + 1)).collect();
        for (english, indonesian) in &pairs {
            assert_ne!(english, indonesian);
            assert!(!english.contains("does not know that command"), "{english}");
        }
        world.ask("/nonsense", "This bot does not know that command.").await;
        assert_eq!(world.db.one::<i64>("SELECT count(*) FROM requests").await, 0);
        world.end().await;
    }
}
