//! What people and models can do that nobody expects.

use std::time::Duration;

use blance_common::Ms;
use blance_testkit::{Answer, Gate, eventually};
use serde_json::json;

use crate::world::{ME, SOON, World, a_moment};

#[tokio::test]
async fn what_nobody_can_read_is_answered_and_other_chats_are_not() {
    let world = World::chatting().await;
    world.link_and_choose().await;
    let chat = json!({"id": ME, "type": "private"});
    let from = json!({"id": ME, "language_code": "en"});
    for (number, (name, value)) in [
        ("location", json!({"latitude": 1.0, "longitude": 2.0})),
        ("contact", json!({"phone_number": "1", "first_name": "x"})),
        ("poll", json!({"id": "1", "question": "?"})),
        ("dice", json!({"emoji": "x", "value": 1})),
        ("story", json!({"id": 1})),
        ("sticker", json!({"file_id": "s"})),
        ("video_note", json!({"file_id": "s"})),
        ("animation", json!({"file_id": "s"})),
    ]
    .into_iter()
    .enumerate()
    {
        let before = world.texts().len();
        let mut message = json!({"message_id": 5_000 + number, "chat": chat, "from": from});
        message[name] = value;
        if name == "animation" {
            message["document"] = json!({"file_id": "s", "file_name": "a.mp4", "file_size": 5});
        }
        world.telegram.push(json!({"message": message}));
        eventually(SOON, async || world.texts().len() == before + 1).await;
        assert!(world.texts()[before].starts_with("I can read text"), "{name}");
    }
    // Nothing of these is an answer to anybody.
    world.telegram.knows(-77);
    let group = json!({"id": -77, "type": "supergroup"});
    let before = world.texts().len();
    world
        .telegram
        .push(json!({"channel_post": {"message_id": 1, "chat": {"id": -78, "type": "channel"}, "text": "/balance"}}));
    world.telegram.push(json!({"edited_message": {"message_id": 1, "chat": chat, "from": from, "text": "/balance"}}));
    world.telegram.push(json!({"message": {"message_id": 1, "chat": group, "from": from, "text": "/balance"}}));
    world.telegram.push(json!({"callback_query": {"id": "g", "from": from, "data": "u:yes", "message": {"message_id": 1, "chat": group}}}));
    world.telegram.push(json!({"callback_query": {"id": "h", "from": {"id": ME}, "data": "u:yes", "message": {"message_id": 1, "chat": {"id": ME + 9, "type": "private"}}}}));
    a_moment().await;
    assert_eq!(world.texts().len(), before);
    assert!(world.telegram.chat(-77).is_empty() && world.accounts.telegram_guest(ME).await.is_ok());
    assert_eq!(world.maker.paid_calls(), 0);
    world.end().await;
}

#[tokio::test]
async fn a_long_text_that_telegram_cuts_is_one_question() {
    let world = World::chatting().await;
    world.link_and_choose().await;
    let gate = Gate::new();
    world.maker.next(Answer::text("One answer.").status_at(&gate));
    world.say(&"a".repeat(4_096));
    world.say(&"b".repeat(3_000));
    world.say("...and this is my question about it?");
    gate.reached().await;
    let sent = world.maker.seen().iter().rfind(|call| call.path.ends_with("/messages")).unwrap().json();
    let question = sent["messages"][0]["content"].as_str().unwrap();
    assert_eq!(question.len(), 4_096 + 1 + 3_000 + 1 + 36);
    assert!(question.ends_with("b\n...and this is my question about it?"));
    // The next one is a message of its own.
    world.say("Hello?");
    world.hears("I am still answering your last message.").await;
    gate.open();
    world.hears("One answer.").await;
    // A command after a long text is a command.
    world.maker.next(Answer::text("Another answer."));
    world.say(&"c".repeat(4_096));
    world.say("/usage");
    world.hears("Another answer.").await;
    world.hears("Last 7 days").await;
    assert_eq!(world.maker.paid_calls(), 2);
    world.end().await;
}

#[tokio::test]
async fn too_many_messages_is_said_in_the_language_that_the_customer_chose() {
    let world = World::open().await;
    world.link().await;
    for number in 1..=21 {
        world.telegram.user_says_in(ME, "id", "/help");
        eventually(SOON, async || world.texts().len() == number).await;
    }
    assert!(world.texts()[20].starts_with("Too many messages."));
    world.end().await;
}

#[tokio::test]
async fn an_answer_without_visible_words_is_not_silence() {
    let world = World::chatting().await;
    world.link_and_choose().await;
    for (number, text) in
        ["![](https://example.org/x)", "\u{200b}\u{200b}", "```\n```", "&nbsp;"].into_iter().enumerate()
    {
        world.maker.next(Answer::text(text));
        world.say("Hi");
        eventually(SOON, async || world.texts().len() == number + 1).await;
        let told = &world.texts()[number];
        assert!(told.starts_with("The model said nothing that can be shown. Your message cost Rp "), "{told}");
    }
    world.end().await;
}

#[tokio::test]
async fn a_model_cannot_place_buttons_pictures_or_dangerous_links() {
    let world = World::chatting().await;
    world.link_and_choose().await;
    let evil = "[Pause](tg://resolve?domain=evil) [a](javascript:x) [b](data:text/html,x) ![p](https://evil.example/?k=1) \
                <a href=\"tg://user?id=5\">you</a> <tg-button data=\"u:yes\">x</tg-button> /unlink \u{202e}gnp.exe";
    world.maker.next(Answer::text(evil));
    world.say("Hi");
    let told = world.hears("Pause").await;
    assert!(told["reply_markup"].is_null() && !told["entities"].to_string().contains("tg:"));
    assert!(!told["entities"].to_string().contains("evil") && !told["text"].as_str().unwrap().contains('\u{202e}'));
    world.stop.now();
}

#[tokio::test]
async fn after_three_hundred_questions_one_can_go_on_the_next_morning() {
    let world = World::chatting().await;
    world.link_and_choose().await;
    world.db.clock.set(Ms::parse("2026-12-23T20:00:00+07:00").unwrap());
    world.maker.always(Answer::text("Yes."));
    let mut answers = 0;
    while answers < 300 {
        world.db.later(Duration::from_secs(5));
        answers += 1;
        world.say("Is it?");
        eventually(SOON, async || world.texts().len() == answers).await;
        // The place is free a moment after the answer is there.
        if world.texts()[answers - 1] != "Yes." {
            panic!("{answers}: {:?}", world.texts().last());
        }
    }
    for more in 1..=2 {
        world.say("One more?");
        eventually(SOON, async || world.texts().len() == 300 + more).await;
        assert!(world.texts()[299 + more].ends_with("You can go on tomorrow."), "{:?}", world.texts().last());
    }
    assert_eq!(world.maker.paid_calls(), 300);
    world.db.clock.set(Ms::parse("2026-12-24T00:00:01+07:00").unwrap());
    world.say("Good morning");
    eventually(SOON, async || world.texts().len() == 303).await;
    assert_eq!(world.texts()[302], "Yes.");
    world.end().await;
}
