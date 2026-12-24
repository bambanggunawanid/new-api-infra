use std::sync::atomic::Ordering;
use std::time::Duration;

use blance_common::Stop;
use blance_testkit::{Answer, Fault, TelegramTrouble, eventually};

use crate::world::{ME, SOON, World, quick};

#[tokio::test]
async fn the_bot_follows_the_jobs_from_one_server_to_the_other() {
    let world = World::chatting().await;
    world.link_and_choose().await;
    world.ask("/keys", "Your keys").await;
    world.servers[0].0.active.store(false, Ordering::SeqCst);
    world.servers[1].0.active.store(true, Ordering::SeqCst);
    // The first one still answers, but says that it does nothing.
    world.maker.next(Answer::text("Moved."));
    world.ask("Hi", "Moved.").await;
    world.servers[0].1.shut_down().await;
    world.ask("/usage", "Last 7 days").await;
    assert!(!world.texts().iter().any(|text| text.contains("not reachable")), "{:?}", world.texts());
    world.end().await;
}

#[tokio::test]
async fn when_no_server_answers_people_are_told() {
    let world = World::chatting().await;
    world.link_and_choose().await;
    for (listener, _) in &world.servers {
        listener.active.store(false, Ordering::SeqCst);
    }
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(6)).await;
    tokio::time::resume();
    world.ask("/balance", "BlanceAI is not reachable right now. Please try again in a few minutes.").await;
    world.servers[1].0.active.store(true, Ordering::SeqCst);
    world.ask("/usage", "Last 7 days").await;
    world.end().await;
}

#[tokio::test]
async fn a_bad_line_to_telegram_loses_no_message_and_answers_none_twice() {
    let world = World::open().await;
    world.link().await;
    for fault in [Fault::Status(502, String::new()), Fault::Close] {
        world.telegram.trouble("getUpdates", TelegramTrouble::Net(fault));
    }
    world
        .telegram
        .trouble("getUpdates", TelegramTrouble::Refuse(409, "Conflict: terminated by other getUpdates request".into()));
    world.ask("/usage", "Last 7 days").await;
    world.ask("/keys", "Your keys").await;
    assert_eq!(world.telegram.chat(ME).len(), 2);
    world.end().await;
}

#[tokio::test]
async fn a_stopping_bot_ends_its_answers_and_leaves_nothing_running() {
    let world = World::chatting().await;
    world.link_and_choose().await;
    world.maker.next(Answer::text("One two three four five six seven eight nine ten.").hang_after(6));
    world.say("count");
    eventually(SOON, async || {
        world
            .telegram
            .calls("sendMessageDraft")
            .iter()
            .any(|call| call.body["text"].as_str().unwrap().starts_with("One"))
    })
    .await;
    world.stop.now();
    assert!(world.stop.wait(SOON).await);
    assert!(world.texts()[0].starts_with("One"));
    assert!(world.texts()[1].starts_with("The bot is being updated"), "{:?}", world.texts());
    // The next one goes on where it ended: what nobody had read is answered.
    world.say("/usage");
    let next = Stop::new();
    world.start(&next, true, quick());
    world.hears("Last 7 days").await;
    next.now();
    assert!(next.wait(SOON).await);
    world.end().await;
}
