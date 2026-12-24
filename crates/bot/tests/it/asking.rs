//! Chat, with `BOT_CHAT=on`.

use std::time::Duration;

use blance_testkit::{Answer, ApiError, End, Gate, Stop, TelegramTrouble, eventually};
use serde_json::{Value, json};

use crate::world::{ME, SOON, World, button};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x02\0\0\0\x90wS\xde";

fn sent(world: &World) -> Value {
    let calls = world.maker.seen();
    calls.iter().rfind(|call| call.path.ends_with("/messages")).unwrap().json()
}

#[tokio::test]
async fn e39_with_chat_off_no_question_reaches_a_model() {
    let world = World::open().await;
    world.link_and_choose().await;
    world.ask("What is Rust?", "This bot does not answer questions.").await;
    world.ask("/model", "This bot does not know that command.").await;
    world.telegram.user_sends_photo(ME, PNG, "what is this?");
    eventually(SOON, async || world.texts().iter().filter(|text| text.contains("does not answer")).count() == 2).await;
    assert_eq!((world.maker.paid_calls(), world.telegram.calls("getFile").len()), (0, 0));
    world.end().await;
}

#[tokio::test]
async fn e39_an_answer_grows_as_a_draft_and_ends_as_a_message() {
    let world = World::chatting().await;
    world.link_and_choose().await;
    let gate = Gate::new();
    world
        .maker
        .next(Answer::text("**Rust** is a language. See [the book](https://example.org/book).").gate_after(5, &gate));
    world.say("What is Rust?");
    let first = world.telegram.wait_for("sendMessageDraft", 1).await;
    assert_eq!((first.body["text"].as_str(), &first.body["can_stop"]), (Some("Thinking"), &json!(true)));
    gate.reached().await;
    let draft = &first.body["draft_id"];
    let growing = eventually(SOON, async || {
        world
            .telegram
            .calls("sendMessageDraft")
            .into_iter()
            .find(|call| call.body["text"].as_str().unwrap().starts_with("Rust"))
    })
    .await;
    assert_eq!((&growing.body["draft_id"], growing.ok()), (draft, true));
    // One answer at a time.
    world.ask("And Go?", "I am still answering your last message.").await;
    gate.open();
    let told = world.hears("Rust is a language. See the book.").await;
    assert_eq!(told["entities"][0]["type"], "bold");
    assert_eq!(told["entities"][1]["url"], "https://example.org/book");
    let body = sent(&world);
    assert_eq!((body["max_tokens"].as_u64(), &body["model"]), (Some(4_096), &json!("m-1")));
    assert!(world.db.one::<i64>("SELECT spent FROM api_keys WHERE kind = 'telegram'").await > 0);

    // The conversation goes along, until it is forgotten.
    world.maker.next(Answer::text("Yes."));
    world.ask("Is it fast?", "Yes.").await;
    let turns = sent(&world)["messages"].clone();
    assert_eq!(turns.as_array().unwrap().len(), 3, "{turns}");
    assert_eq!(turns[0]["content"], "What is Rust?");
    assert!(turns[1]["content"].as_str().unwrap().contains("the book"));
    world.ask("/new", "A new conversation. The old one is forgotten.").await;
    world.maker.next(Answer::text("Hello."));
    world.ask("Hi", "Hello.").await;
    assert_eq!(sent(&world)["messages"].as_array().unwrap().len(), 1);
    // Nothing of it is in the database.
    world.db.later(Duration::from_secs(86_401));
    world.maker.next(Answer::text("Again."));
    world.ask("Hi again", "Again.").await;
    assert_eq!(sent(&world)["messages"].as_array().unwrap().len(), 1, "24 hours are over");
    world.end().await;
}

#[tokio::test]
async fn stop_ends_the_model_and_keeps_what_was_written() {
    let world = World::chatting().await;
    world.link_and_choose().await;
    world.maker.next(Answer::text("One two three four five six seven eight nine ten.").hang_after(6));
    world.say("count");
    let draft = eventually(SOON, async || {
        world
            .telegram
            .calls("sendMessageDraft")
            .into_iter()
            .find(|call| call.body["text"].as_str().unwrap().starts_with("One"))
    })
    .await;
    // A press on an old draft stops nothing.
    let number = draft.body["draft_id"].as_i64().unwrap();
    world.telegram.user_presses_stop(ME, number + 5);
    world.telegram.user_presses_stop(ME, number);
    let told = world.hears("Stopped. You paid Rp ").await;
    assert!(told["text"].as_str().unwrap().ends_with(" for your message and the part above."));
    assert!(world.texts()[0].starts_with("One"), "{:?}", world.texts());
    let call = world.maker.wait_for_call(|call| call.path.ends_with("/messages")).await;
    assert_eq!(call.ended_within(SOON).await, End::ClientLeft, "the model does not go on writing");
    eventually(SOON, async || world.db.one::<i64>("SELECT count(*) FROM holds").await == 0).await;
    world.end().await;
}

#[tokio::test]
async fn no_model_is_asked_before_somebody_has_chosen_one() {
    let world = World::chatting().await;
    world.link().await;
    let choose = world.ask("Hello", "Choose the model that answers, then send your message.").await;
    assert_eq!(world.maker.paid_calls(), 0);
    world.press(&choose, "m-1");
    world.hears("m-1 answers from now on. Send a message.").await;
    assert_eq!(world.db.one::<String>("SELECT model FROM telegram_links").await, "m-1");
    world.maker.next(Answer::text("Hi."));
    world.ask("Hello", "Hi.").await;
    let current = world.ask("/model", "m-1 answers now.").await;
    assert_eq!(button(&current, "✓ m-1"), "m:set:m-1");
    world.telegram.user_presses(ME, current["message_id"].as_i64().unwrap(), "m:set:m-2");
    world.hears("This model is not offered any more.").await;
    // A model that has gone since then.
    world.db.sql("UPDATE models SET state = 'off'").await;
    world.ask("Hello?", "This model is not offered any more. Choose another with /model.").await;
    world.ask("/model", "No model can answer here at the moment.").await;
    world.end().await;
}

#[tokio::test]
async fn many_models_come_in_pages_with_the_most_used_first() {
    let world = World::chatting().await;
    let provider = world.db.provider("Maker Two", "https://two.example", "x").await;
    for number in 0..11 {
        world.db.model(&format!("z-{number:02}"), provider).await;
    }
    world.link().await;
    let used = world.db.one::<i64>("SELECT id FROM models WHERE slug = 'z-07'").await;
    let model =
        blance_testkit::TestModel { id: blance_common::ModelId(used), slug: "z-07".into(), ..world.model.clone() };
    world.db.request(&world.key, &model, 5).await;
    let first = world.ask("/model", "Choose the model").await;
    assert_eq!(first["reply_markup"]["inline_keyboard"][0][0]["text"], "z-07");
    world.press(&first, "Next");
    let second = eventually(SOON, async || {
        world.telegram.chat(ME).pop().filter(|message| message["reply_markup"].to_string().contains("Previous"))
    })
    .await;
    assert_eq!(second["reply_markup"]["inline_keyboard"].as_array().unwrap().len(), 5);
    world.end().await;
}

#[tokio::test]
async fn pictures_and_files_go_along_from_memory_and_are_not_kept() {
    let world = World::chatting().await;
    world.link_and_choose().await;
    world.maker.next(Answer::text("A dot."));
    world.telegram.user_sends_photo(ME, [PNG, &[7; 2_000]].concat(), "What is this?");
    world.hears("A dot.").await;
    let turn = sent(&world)["messages"][0]["content"].clone();
    assert_eq!((&turn[0]["type"], &turn[0]["source"]["media_type"]), (&json!("image"), &json!("image/png")));
    assert_eq!(turn[1]["text"], "What is this?");
    world.maker.next(Answer::text("Notes about hunter2."));
    world.telegram.user_sends_document(ME, "notes.txt", "text/plain", "my notes: hunter2");
    world.hears("Notes about hunter2.").await;
    let turns = sent(&world)["messages"].clone();
    assert!(turns[0]["content"].as_str().unwrap().starts_with("[The file \"photo.jpg\" was sent"), "{turns}");
    assert!(turns[2]["content"].to_string().contains("my notes: hunter2"));

    // An album is several messages. One question must not become three.
    world.maker.next(Answer::text("One of them."));
    for number in 0..3 {
        let file = world.telegram.add_file(PNG);
        let photo = json!([{"file_id": file, "width": 5, "height": 5, "file_size": PNG.len()}]);
        world.telegram.push(json!({"message": {"message_id": 900 + number, "media_group_id": "g1", "photo": photo,
            "chat": {"id": ME, "type": "private"}, "from": {"id": ME, "language_code": "en"}}}));
    }
    world.hears("One of them.").await;
    world.hears("I read one file for each message. Only the first one was used.").await;
    assert_eq!((world.maker.paid_calls(), world.texts().len()), (3, 4));
    world.end().await;
}

#[tokio::test]
async fn what_a_model_cannot_read_is_refused_before_anything_is_paid() {
    let world = World::chatting().await;
    world.link_and_choose().await;
    world.db.sql("UPDATE models SET features = '[\"tools\"]'").await;
    world.telegram.user_sends_photo(ME, PNG, "?");
    world.hears("m-1 cannot read pictures. Nothing was sent.").await;
    world.telegram.user_sends_document(ME, "a.pdf", "application/pdf", &b"%PDF-1.7\n1 0 obj"[..]);
    world.hears("m-1 cannot read PDF files.").await;
    world.telegram.user_sends_document(ME, "a.zip", "application/zip", &b"PK\x03\x04\0\0\0\xff\xfe"[..]);
    world.hears("I can read text, pictures (PNG, JPEG, GIF, WebP), PDF files and text files.").await;
    world.telegram.user_sends_document(ME, "big.pdf", "application/pdf", vec![b'x'; 10 * 1024 * 1024 + 1]);
    world.hears("This file is larger than 10 MB.").await;
    world.telegram.user_sends_document(ME, "big.txt", "text/plain", vec![b'x'; 3 * 1024 * 1024]);
    world.hears("This text is larger than 1 MB.").await;
    world.telegram.push(json!({"message": {"message_id": 990, "voice": {"file_id": "v"},
        "chat": {"id": ME, "type": "private"}, "from": {"id": ME, "language_code": "en"}}}));
    eventually(SOON, async || world.texts().iter().filter(|text| text.starts_with("I can read")).count() == 2).await;
    world
        .telegram
        .trouble("getFile", TelegramTrouble::Refuse(400, "Bad Request: file is temporarily unavailable".into()));
    world.telegram.user_sends_document(ME, "x.txt", "text/plain", "x");
    world.hears("The file could not be fetched from Telegram.").await;
    assert_eq!(world.maker.paid_calls(), 0);
    world.end().await;
}

#[tokio::test]
async fn an_answer_that_breaks_says_what_was_paid() {
    let world = World::chatting().await;
    world.link_and_choose().await;
    world.maker.next(Answer::text("One two three four five six seven eight nine ten.").cut_after(6));
    world.ask("count", "The answer was cut off. You paid Rp ").await;
    let paid: blance_money::Micros = world.db.one("SELECT cost FROM requests").await;
    let told = format!("You paid {} for your message and the part above.", blance_money::text::rupiah_exact(paid));
    assert!(world.texts().last().unwrap().contains(&told), "{:?}", world.texts());

    world.maker.always(Answer::error(ApiError::new(529, "overloaded_error", "Overloaded")));
    world.ask("again", "This model is not answering right now. You were not charged.").await;
    world.end().await;
}

#[tokio::test]
async fn money_and_caps_are_told_with_their_amounts() {
    let world = World::chatting().await;
    world.link_and_choose().await;
    let row: i64 = world.db.one("SELECT id FROM api_keys WHERE kind = 'telegram'").await;
    world.db.sql(format!("UPDATE api_keys SET cap = 5000000 WHERE id = {row}")).await;
    let told = world.ask("Hello", "This bot has reached its cap of Rp 5 for this month.").await;
    assert!(told["text"].as_str().unwrap().ends_with("on our website, under Keys."));
    world
        .db
        .sql(format!("UPDATE api_keys SET state = 'paused', state_by = 'customer', state_at = 1 WHERE id = {row}"))
        .await;
    world.ask("Hello", "The key of this bot is paused or stopped").await;
    world.delete_the_bots_key().await;
    world.ask("Hello", "The key of this bot was deleted").await;
    assert_eq!(world.maker.paid_calls(), 0);
    world.end().await;
}

#[tokio::test]
async fn a_balance_that_does_not_cover_an_answer_starts_none() {
    let world = World::with_credit(true, 10).await;
    world.link_and_choose().await;
    let told = world.ask("Hello", "Your balance is Rp 10,00. This answer could cost up to Rp ").await;
    assert!(told["text"].as_str().unwrap().ends_with(", so it was not started."));
    assert_eq!(world.maker.paid_calls(), 0);
    world.end().await;
}

#[tokio::test]
async fn a_long_answer_becomes_several_messages_and_a_model_cannot_make_a_button() {
    let world = World::chatting().await;
    world.link_and_choose().await;
    let long = "A sentence of a long answer. ".repeat(300);
    world.maker.next(
        Answer::text(&format!(
            "{long}\n\n<tg-button data=\"k:pause\">Pause</tg-button> ![x](https://example.org/leak)"
        ))
        .stop(Stop::Limit),
    );
    world.say("Tell me everything");
    world.hears("This is the longest answer the bot gives. Write \"go on\" for the rest.").await;
    let calls = world.telegram.calls("sendMessage");
    assert_eq!(calls.len(), 4);
    assert!(
        calls
            .iter()
            .all(|call| call.ok() && call.body.get("reply_markup").is_none() && call.body.get("parse_mode").is_none())
    );
    assert!(world.texts()[2].contains("<tg-button"), "it stays visible text");
    world.maker.next(Answer::empty());
    world.ask("And?", "The model said nothing that can be shown. Your message cost Rp ").await;
    world.maker.next(Answer::text("No.").stop(Stop::Refused("cyber".into())));
    let told = world.ask("Bad?", "The model does not want to answer this. You paid Rp ").await;
    assert!(told["text"].as_str().unwrap().ends_with("the part above."), "{told}");
    world.end().await;
}

#[tokio::test]
async fn telegram_may_be_slow_or_refuse_drafts_and_the_answer_still_comes() {
    let world = World::chatting().await;
    world.link_and_choose().await;
    world.telegram.trouble("sendMessageDraft", TelegramTrouble::TooMany(30));
    world.telegram.trouble("sendMessage", TelegramTrouble::Refuse(400, "Bad Request: can't parse entities".into()));
    world.maker.next(Answer::text("**Fine.**").gap(Duration::from_millis(5)));
    let told = world.ask("Hi", "Fine.").await;
    assert!(told.get("entities").is_none(), "the same words without the styles");
    assert_eq!(world.telegram.calls("sendMessageDraft").len(), 1, "no view before Telegram allows it");
    world.end().await;
}
