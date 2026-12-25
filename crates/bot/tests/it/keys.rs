use std::time::Duration;

use blance_testkit::eventually;

use crate::world::{ME, SOON, World, button};

#[tokio::test]
async fn e39_a_key_is_paused_with_one_press_and_taken_back_with_another() {
    let world = World::open().await;
    world.link().await;
    let list = world.ask("/keys", "Your keys").await;
    let text = list["text"].as_str().unwrap();
    assert!(text.contains("Production\nNot used yet. Rp 0 of Rp 100.000 used."), "{text}");
    world.press(&list, "Pause Production");
    let paused = world.hears("The key \"Production\" is paused. Requests with it are refused.").await;
    assert_eq!(paused["message_id"], list["message_id"]);
    assert!(paused["text"].as_str().unwrap().contains("Production\nPaused."));
    let state = format!("SELECT state FROM api_keys WHERE id = {}", world.key.row.0);
    assert_eq!(world.db.one::<String>(state.clone()).await, "paused");
    world.press(&paused, "Undo: resume Production");
    world.hears("The key \"Production\" works again.").await;
    assert_eq!(world.db.one::<String>(state).await, "active");
    world.end().await;
}

#[tokio::test]
async fn after_ten_minutes_or_for_somebody_elses_pause_only_the_website_resumes() {
    let world = World::open().await;
    world.link().await;
    let list = world.ask("/keys", "Your keys").await;
    world.press(&list, "Pause Production");
    let paused = world.hears("is paused").await;
    world.db.later(Duration::from_secs(601));
    world.press(&paused, "Undo");
    world.hears("This key can no longer be resumed here.").await;
    // A key of somebody else, a key that does not exist, and no key at all.
    let stranger = world.db.customer("eve").await;
    let hers = world.db.key(&stranger).await;
    let message = list["message_id"].as_i64().unwrap();
    for (number, data) in
        [format!("k:pause:1:{}", hers.id), "k:pause:1:key_0000000000000000".to_owned()].iter().enumerate()
    {
        world.telegram.user_presses(ME, message, data);
        eventually(SOON, async || world.telegram.calls("answerCallbackQuery").len() == 3 + number).await;
        world.hears("This key does not exist any more.").await;
    }
    for data in ["k:pause:1:nonsense", "k:pause:1", "zzz", "", "s:low_balance", "m:set:m-1", "k:pause:1:key_1:2"] {
        world.telegram.user_presses(ME, message, data);
    }
    eventually(SOON, async || world.telegram.calls("answerCallbackQuery").len() == 11).await;
    let sql = format!("SELECT state FROM api_keys WHERE id = {}", hers.row.0);
    assert_eq!(world.db.one::<String>(sql).await, "active");
    world.end().await;
}

#[tokio::test]
async fn many_keys_are_shown_eight_at_a_time() {
    let world = World::open().await;
    for number in 0..18 {
        world.db.key_with(&world.buyer, |key| key.name = format!("k{number:02}")).await;
    }
    world.link().await;
    // With the bot's own key there are 20.
    let first = world.ask("/keys", ", page 1 of 3").await;
    assert_eq!(first["reply_markup"]["inline_keyboard"].as_array().unwrap().len(), 9);
    assert_eq!(button(&first, "Next"), "k:2");
    world.press(&first, "Next");
    let second = world.hears(", page 2 of 3").await;
    world.press(&second, "Next");
    let third = world.hears(", page 3 of 3").await;
    assert_eq!(third["message_id"], first["message_id"]);
    assert_eq!(button(&third, "Previous"), "k:2");
    // A page that does not exist any more is the last one.
    world.telegram.user_presses(ME, third["message_id"].as_i64().unwrap(), "k:99");
    world.telegram.wait_for("editMessageText", 3).await;
    world.hears(", page 3 of 3").await;
    world.end().await;
}

#[tokio::test]
async fn every_pause_of_the_bot_can_be_taken_back_for_ten_minutes_from_any_page() {
    let world = World::open().await;
    for number in 0..9 {
        world.db.key_with(&world.buyer, |key| key.name = format!("k{number}")).await;
    }
    world.link().await;
    let list = world.ask("/keys", ", page 1 of 2").await;
    world.press(&list, "Pause k8");
    let one = world.hears("The key \"k8\" is paused.").await;
    world.press(&one, "Pause k7");
    let both = world.hears("The key \"k7\" is paused.").await;
    assert_eq!((undos(&both), both["reply_markup"]["inline_keyboard"].as_array().unwrap().len()), (2, 2 + 6 + 1));
    world.press(&both, "Next");
    assert_eq!(undos(&world.hears(", page 2 of 2").await), 2);
    let again = world.ask("/keys", ", page 1 of 2").await;
    world.db.later(Duration::from_secs(300));
    world.press(&again, "Undo: resume k8");
    let left = world.hears("The key \"k8\" works again.").await;
    assert_eq!(undos(&left), 1);
    world.db.later(Duration::from_secs(301));
    world.say("/keys");
    let late = eventually(SOON, async || world.telegram.chat(ME).into_iter().nth(2)).await;
    assert_eq!(undos(&late), 0, "after ten minutes the button would promise too much");
    world.end().await;
}

fn undos(message: &serde_json::Value) -> usize {
    message["reply_markup"].to_string().matches("Undo: resume").count()
}

#[tokio::test]
async fn a_pause_of_the_website_is_not_promised_an_undo() {
    let world = World::open().await;
    world.link().await;
    let list = world.ask("/keys", "Your keys").await;
    world.accounts.pause_key(&world.visit(), world.key.id, false).await.unwrap();
    world.press(&list, "Pause Production");
    let told = world.hears("The key \"Production\" was paused already. You can resume it on our website").await;
    assert_eq!(undos(&told), 0);
    world.end().await;
}
