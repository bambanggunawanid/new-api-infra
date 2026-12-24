//! What was paid is told and arrives, whatever Telegram and the server do.

use std::sync::atomic::Ordering;
use std::time::Duration;

use blance_money::Micros;
use blance_testkit::{Answer, Fault, TelegramTrouble, eventually};
use serde_json::json;

use crate::world::{ME, SOON, World, a_moment, button, count};

#[tokio::test]
async fn stop_before_a_word_was_written_tells_what_the_question_cost() {
    let world = World::chatting().await;
    world.link_and_choose().await;
    // A long question, the model thinks, and the person presses Stop before the first word.
    world.maker.next(Answer::text("One two three.").think(400).hang_after(3));
    world.say(&"word ".repeat(700));
    let draft = world.telegram.wait_for("sendMessageDraft", 1).await;
    world.maker.wait_for_call(|call| call.path.ends_with("/messages")).await;
    // The server names the request with the head of its answer.
    a_moment().await;
    world.telegram.user_presses_stop(ME, draft.body["draft_id"].as_i64().unwrap());
    let told = world.hears("Stopped.").await;
    let cost: Micros = world.db.one("SELECT cost FROM requests").await;
    assert!(cost.is_positive());
    let words = format!("Stopped. Your message cost {}.", blance_money::text::rupiah_exact(cost));
    assert_eq!(told["text"], words.as_str());
    world.end().await;
}

#[tokio::test]
async fn when_the_server_goes_in_the_middle_of_an_answer_its_price_is_told() {
    let world = World::chatting().await;
    world.link_and_choose().await;
    world.maker.next(Answer::text("One two three four five six seven eight nine ten.").hang_after(6));
    world.say("count");
    eventually(SOON, async || {
        world.telegram.calls("sendMessageDraft").iter().any(|c| c.body["text"].as_str().unwrap().starts_with("One"))
    })
    .await;
    world.servers[1].0.active.store(true, Ordering::SeqCst);
    world.servers[0].0.active.store(false, Ordering::SeqCst);
    world.servers[0].1.shut_down().await;
    let told = world.hears("The answer was cut off.").await;
    let cost: Micros = world.db.one("SELECT cost FROM requests").await;
    assert!(told["text"].as_str().unwrap().contains(&blance_money::text::rupiah_exact(cost)));
    world.ask("/keys", "Your keys").await;
    world.end().await;
}

/// Asks once while Telegram has this trouble with the answer.
async fn ask_with(trouble: TelegramTrouble) -> World {
    let world = World::chatting().await;
    world.link_and_choose().await;
    world.telegram.trouble("sendMessage", trouble);
    world.maker.next(Answer::text("The answer that was paid."));
    world.say("Hi");
    world
}

#[tokio::test]
async fn a_paid_answer_comes_after_telegram_has_refused_it_for_a_while() {
    let refused = |code| json!({"ok": false, "error_code": code, "description": "Bad Gateway"}).to_string();
    for trouble in [
        TelegramTrouble::Net(Fault::Status(502, refused(502))),
        TelegramTrouble::TooMany(31),
        TelegramTrouble::TooMany(200),
    ] {
        let world = ask_with(trouble).await;
        world.hears_after_a_while("The answer that was paid.").await;
        a_moment().await;
        assert_eq!(world.texts().len(), 1, "{:?}", world.texts());
        world.end().await;
    }
}

#[tokio::test]
async fn an_answer_that_may_have_got_lost_is_not_repeated_but_can_be_had_again_for_nothing() {
    for (fault, came) in [(Fault::Close, 0), (Fault::Status(502, "<html>".into()), 0), (Fault::LoseAnswer, 1)] {
        let world = ask_with(TelegramTrouble::Net(fault)).await;
        let note = world.hears("Telegram did not confirm the whole answer").await;
        assert_eq!(count(&world.texts(), "The answer that was paid."), came);
        world.press(&note, "Send the answer again");
        eventually(SOON, async || count(&world.texts(), "The answer that was paid.") == came + 1).await;
        let note = world.hears("The answer is sent again below.").await;
        assert!(note["reply_markup"].is_null(), "the button has done its work");
        assert_eq!(world.maker.paid_calls(), 1);
        // Only the last answer is kept.
        world.maker.next(Answer::text("Something else."));
        world.ask("And?", "Something else.").await;
        let mut notes = world.telegram.calls("sendMessage").into_iter();
        let old = notes.find(|call| !call.body["reply_markup"].is_null()).unwrap().body;
        world.telegram.user_presses(ME, note["message_id"].as_i64().unwrap(), &button(&old, "Send"));
        world.hears("The bot no longer has this answer.").await;
        world.end().await;
    }
}

#[tokio::test]
async fn a_long_answer_of_which_a_part_got_lost_goes_on_and_says_so() {
    let world = World::chatting().await;
    world.link_and_choose().await;
    world.telegram.trouble("sendMessage", TelegramTrouble::Net(Fault::Slow(Duration::ZERO)));
    world.telegram.trouble("sendMessage", TelegramTrouble::Net(Fault::Status(500, "{}".into())));
    let lines: String = (0..300).map(|n| format!("Sentence {n} of a long answer. ")).collect();
    world.maker.next(Answer::text(&lines));
    world.say("Tell me everything");
    let note = world.hears("Telegram did not confirm the whole answer").await;
    let texts = world.texts();
    assert_eq!(texts.len(), 3, "the first part, the last part and the note");
    assert!(texts[0].starts_with("Sentence 0 ") && texts[1].ends_with("Sentence 299 of a long answer."));
    world.press(&note, "Send the answer again");
    eventually(SOON, async || world.texts().len() == 6).await;
    let again = world.texts()[3..].join(" ");
    assert!((0..300).all(|n| again.contains(&format!("Sentence {n} "))));
    world.end().await;
}

#[tokio::test]
async fn when_telegram_asks_for_a_pause_the_chat_is_left_alone_until_then() {
    let world = World::open().await;
    world.link().await;
    world.telegram.trouble("sendPhoto", TelegramTrouble::TooMany(60));
    world.say("/balance");
    world.say("/help");
    world.hears_after_a_while("Commands").await;
    let calls = world.telegram.all_calls();
    let to_me: Vec<_> =
        calls.iter().filter(|call| call.body["chat_id"].to_string().trim_matches('"') == ME.to_string()).collect();
    let methods: Vec<_> = to_me.iter().map(|call| call.method.as_str()).collect();
    assert_eq!(methods, ["sendPhoto", "sendPhoto", "sendMessage"], "the picture comes, and no words in its place");
    assert!(to_me[1].at - to_me[0].at >= Duration::from_secs(60));
    // A picture that Telegram does not like at all is replaced by its words.
    world.telegram.trouble("sendPhoto", TelegramTrouble::Refuse(400, "Bad Request: PHOTO_INVALID_DIMENSIONS".into()));
    world.say("/balance");
    eventually(SOON, async || {
        world.telegram.calls("sendMessage").iter().any(|c| c.body["text"].as_str().unwrap().starts_with("Balance: "))
    })
    .await;
    world.end().await;
}
