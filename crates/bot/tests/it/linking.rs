use std::time::Duration;

use blance_shapes::CapPeriod;
use blance_testkit::{Answer, eventually};
use serde_json::json;

use crate::world::{ME, RP, SOON, World, a_moment, button, count, sees};

#[tokio::test]
async fn e39_connecting_needs_connect_here_and_allow_on_the_website() {
    let world = World::open().await;
    let stranger = world.ask("/start", "This bot works with your BlanceAI account.").await;
    assert!(stranger["reply_markup"].is_null());

    let (id, code) = world.offer().await;
    let question =
        world.ask(&format!("/start {code}"), "Connect this Telegram to the account a***n@example.com?").await;
    let text = question["text"].as_str().unwrap();
    assert!(text.contains("Only do this if you just pressed Connect on our website yourself."), "{text}");
    assert!(text.contains("a cap of Rp 25.000 per month"), "{text}");
    assert_eq!(world.db.one::<String>("SELECT state FROM telegram_links").await, "offered", "looking changes nothing");

    world.press(&question, "Connect");
    let waiting = world.hears("tekan Allow").await;
    assert_eq!(waiting["message_id"], question["message_id"], "the question is gone");
    assert!(waiting["reply_markup"].is_null());
    let name = "SELECT claimed_name || '|' || coalesce(claimed_username, 'none') || '|' || language || '|' || state \
                FROM telegram_links";
    assert_eq!(
        world.db.one::<String>(name).await,
        "Rina|none|id|claimed",
        "a press comes from an app in Indonesian here"
    );
    assert!(world.accounts.telegram_guest(ME).await.is_err(), "nothing works yet");
    world.say("/balance");
    eventually(SOON, async || world.texts().iter().filter(|text| text.contains("Allow")).count() == 2).await;

    world.accounts.allow_telegram(&world.visit(), id).await.unwrap();
    world.hears("Terhubung. Pemberitahuan akan masuk ke sini.").await;
    world.end().await;
}

#[tokio::test]
async fn e39_a_forwarded_link_connects_nothing_by_itself() {
    let world = World::open().await;
    let (_, code) = world.offer().await;
    let question = world.ask(&format!("/start {code}"), "Only do this if").await;
    world.press(&question, "Cancel");
    world.hears("Tidak dihubungkan.").await;
    assert_eq!(world.db.one::<String>("SELECT state FROM telegram_links").await, "offered");
    // Refuse on the website: the person hears that it did not work.
    let question = world.ask(&format!("/start {code}"), "Only do this if").await;
    world.press(&question, "Connect");
    let claimed = "SELECT state = 'claimed' FROM telegram_links";
    eventually(SOON, async || world.db.one::<bool>(claimed).await).await;
    let id = world.accounts.telegram_links(&world.visit().customer).await.unwrap()[0].id;
    world.accounts.end_telegram(&world.visit(), id).await.unwrap();
    world.hears("Telegram ini tidak terhubung").await;
    world.end().await;
}

#[tokio::test]
async fn a_link_works_once_and_after_five_wrong_ones_there_is_silence() {
    let world = World::open().await;
    for _ in 0..4 {
        world.say("/start 7Kq2mZ0aBcDeFgHiJkLmNo");
    }
    eventually(SOON, async || world.texts().len() == 4).await;
    assert!(world.texts().iter().all(|text| text.contains("has expired or was already used")), "{:?}", world.texts());
    world.ask("/start ../../x", "Too many links that do not work.").await;
    let (_, code) = world.offer().await;
    world.say(&format!("/start {code}"));
    world.ask("/privacy", "What this bot keeps").await;
    assert_eq!(world.texts().len(), 6, "a right code is not looked at either");
    world.db.later(Duration::from_secs(3_601));
    let (_, code) = world.offer().await;
    world.ask(&format!("/start {code}"), "Connect this Telegram").await;
    world.end().await;
}

#[tokio::test]
async fn a_stranger_gets_one_answer_a_minute_but_can_always_read_about_privacy() {
    let world = World::open().await;
    world.ask("hello", "This bot works with your BlanceAI account.").await;
    world.say("hello?");
    world.say("/balance");
    let privacy = world.ask("/privacy", "What it does not keep").await;
    assert!(privacy["text"].as_str().unwrap().contains("write to support@example.com"));
    world
        .ask(
            "/paysupport",
            "We do not take payments in Telegram. For questions about a payment, write to support@example.com.",
        )
        .await;
    assert_eq!(world.texts().len(), 3);
    world.db.later(Duration::from_secs(61));
    world.say("hello");
    eventually(SOON, async || world.texts().len() == 4).await;
    // Twenty messages a minute, one sentence, then nothing.
    for _ in 0..30 {
        world.say("/help");
    }
    world.hears("Too many messages. Please wait a minute.").await;
    world.telegram.user_says(ME + 1, "halo");
    sees(&world.telegram, ME + 1, "Bot ini untuk akun BlanceAI kamu.").await;
    assert_eq!(world.texts().len(), 4 + 19 + 1);
    world.end().await;
}

#[tokio::test]
async fn unlinking_asks_once_and_ends_the_key() {
    let world = World::open().await;
    world.link().await;
    world.ask("/start", "Connected. You will get notices here.").await;
    let question = world.ask("/unlink", "Disconnect this Telegram?").await;
    world.press(&question, "No");
    world.hears("Nothing was changed.").await;
    let question = world.ask("/unlink", "Disconnect this Telegram?").await;
    world.press(&question, "Yes");
    world.hears("Disconnected.").await;
    assert_eq!(world.db.one::<String>("SELECT state FROM telegram_links").await, "ended");
    assert_eq!(world.db.one::<String>("SELECT state FROM api_keys WHERE kind = 'telegram'").await, "deleted");
    // An old button does nothing any more.
    let id = question["message_id"].as_i64().unwrap();
    let press = world.telegram.user_presses(ME, id, &button(&question, "Yes"));
    world.hears("Bot ini untuk akun").await;
    assert!(
        world.telegram.calls("answerCallbackQuery").iter().any(|call| call.body["callback_query_id"] == press.as_str())
    );
    world.end().await;
}

#[tokio::test]
async fn somebody_who_is_connected_moves_to_another_account_only_with_allow() {
    let world = World::open().await;
    let old = world.link().await;
    let (id, code) = world.offer().await;
    let question = world.ask(&format!("/start {code}"), "The old connection ends when you press Allow").await;
    world.press(&question, "Connect");
    world.hears("press Allow. The page waits").await;
    assert_eq!(world.accounts.telegram_guest(ME).await.unwrap().link, old);
    assert!(!world.texts().iter().any(|text| text.starts_with("Connected.")));
    world.accounts.allow_telegram(&world.visit(), id).await.unwrap();
    world.hears("Connected. You will get notices here.").await;
    assert_eq!(world.accounts.telegram_guest(ME).await.unwrap().link, id);
    world.end().await;
}

#[tokio::test]
async fn an_account_on_hold_is_told_so_and_nothing_else_works() {
    let world = World::open().await;
    world.link().await;
    let user = world.buyer.user.0;
    world.db.sql(format!("UPDATE users SET state = 'frozen' WHERE id = {user}")).await;
    world.ask("/balance", "Your account is on hold. Until that is settled, this bot does nothing.").await;
    assert!(world.telegram.calls("sendPhoto").is_empty());
    world.end().await;
}

#[tokio::test]
async fn a_barred_person_cannot_connect() {
    let world = World::open().await;
    let (_, code) = world.offer().await;
    let question = world.ask(&format!("/start {code}"), "Connect this Telegram").await;
    let hash = world.db.store.vault().mac(blance_vault::Domain::Barred, format!("telegram|{ME}").as_bytes());
    world
        .db
        .write(move |tx| {
            let sql = "INSERT INTO barred (kind, value_hash, reason, created_at, delete_after)
                       VALUES ('telegram', ?1, 'test', ?2, ?3)";
            tx.execute(sql, (hash, tx.now(), i64::MAX / 2))?;
            Ok(())
        })
        .await;
    world.press(&question, "Connect");
    world.hears("Akun Telegram ini tidak bisa dihubungkan.").await;
    world.end().await;
}

#[tokio::test]
async fn the_bot_writes_in_private_chats_only() {
    let world = World::open().await;
    world.telegram.knows(-55);
    let chat = json!({"id": -55, "type": "group"});
    world
        .telegram
        .push(json!({"my_chat_member": {"chat": chat, "from": {"id": 9}, "new_chat_member": {"status": "member"}}}));
    world.telegram.wait_for("leaveChat", 1).await;
    world.telegram.push(json!({"message": {"message_id": 1, "chat": chat, "from": {"id": 9}, "text": "/balance"}}));
    world.telegram.wait_for("leaveChat", 2).await;
    // Another bot, a pinned message and a button of a stranger's message are nobody's question.
    let me = json!({"id": ME, "type": "private"});
    world
        .telegram
        .push(json!({"message": {"message_id": 2, "chat": me, "from": {"id": ME, "is_bot": true}, "text": "/help"}}));
    world.telegram.push(json!({"message": {"message_id": 3, "chat": me, "from": {"id": ME}, "pinned_message": {}}}));
    world
        .telegram
        .push(json!({"message": {"message_id": 4, "chat": me, "from": {"id": ME}, "text": "/help@other_bot"}}));
    world.telegram.push(json!({"callback_query": {"id": "x", "from": {"id": ME}, "data": "b"}}));
    world.telegram.wait_for("answerCallbackQuery", 1).await;
    world.ask("/HELP@mock_bot", "Commands\n/balance: ").await;
    // The first is the answer to "/help@other_bot", which is no command of ours: a stranger's text.
    assert!(world.texts().len() <= 2 && world.telegram.chat(-55).is_empty(), "{:?}", world.texts());
    assert_eq!(world.db.one::<i64>("SELECT count(*) FROM telegram_links").await, 0);
    world.end().await;
}

#[tokio::test]
async fn of_two_people_with_one_link_only_the_first_can_be_allowed() {
    let world = World::open().await;
    let (id, code) = world.offer().await;
    let other = ME + 1;
    let mine = world.ask(&format!("/start {code}"), "Connect this Telegram").await;
    world.telegram.user_says_in(other, "en", &format!("/start {code}"));
    let theirs = sees(&world.telegram, other, "Connect this Telegram").await;
    world.telegram.user_presses(other, theirs["message_id"].as_i64().unwrap(), &button(&theirs, "Connect"));
    sees(&world.telegram, other, "tekan Allow").await;
    world.press(&mine, "Connect");
    world.hears("sudah kedaluwarsa atau sudah dipakai").await;
    world.accounts.allow_telegram(&world.visit(), id).await.unwrap();
    sees(&world.telegram, other, "Terhubung.").await;
    a_moment().await;
    assert_eq!(count(&world.texts(), "Terhubung."), 0);
    assert!(world.accounts.telegram_guest(ME).await.is_err());
    // The old button and the old code do nothing more.
    world.telegram.user_presses(ME, mine["message_id"].as_i64().unwrap(), &format!("l:yes:{code}"));
    a_moment().await;
    assert!(world.accounts.telegram_guest(ME).await.is_err());
    world.end().await;
}

#[tokio::test]
async fn somebody_who_claims_two_links_hears_once_that_they_are_connected() {
    let world = World::open().await;
    world.link().await;
    let mut last = None;
    for _ in 0..2 {
        let (id, code) = world.offer().await;
        world.say(&format!("/start {code}"));
        let question = eventually(SOON, async || {
            world.telegram.chat(ME).into_iter().find(|m| m["reply_markup"].to_string().contains(&code))
        })
        .await;
        world.press(&question, "Connect");
        a_moment().await;
        last = Some(id);
    }
    world.accounts.allow_telegram(&world.visit(), last.unwrap()).await.unwrap();
    world.hears("Connected.").await;
    a_moment().await;
    assert_eq!(count(&world.texts(), "Connected."), 1, "{:?}", world.texts());
    world.end().await;
}

#[tokio::test]
async fn refuse_on_the_website_is_told_at_once_and_an_old_connection_stays() {
    let world = World::open().await;
    world.link().await;
    let (id, code) = world.offer().await;
    let question = world.ask(&format!("/start {code}"), "The old connection ends").await;
    world.press(&question, "Connect");
    world.hears("press Allow. The page waits").await;
    world.accounts.end_telegram(&world.visit(), id).await.unwrap();
    world.hears("Nothing was changed: Allow was not pressed on the website. The old connection stays.").await;
    world.db.later(Duration::from_secs(700));
    a_moment().await;
    assert_eq!(world.texts().len(), 2, "told once: {:?}", world.texts());
    assert!(world.accounts.telegram_guest(ME).await.is_ok());

    // Somebody who had no connection has none now.
    let other = ME + 1;
    let (id, code) = world.offer().await;
    world.telegram.user_says_in(other, "en", &format!("/start {code}"));
    let question = sees(&world.telegram, other, "Connect this Telegram").await;
    world.telegram.user_presses(other, question["message_id"].as_i64().unwrap(), &button(&question, "Connect"));
    sees(&world.telegram, other, "tekan Allow").await;
    world.accounts.end_telegram(&world.visit(), id).await.unwrap();
    sees(&world.telegram, other, "Telegram ini tidak terhubung: Allow tidak ditekan di situs web.").await;
    world.end().await;
}

#[tokio::test]
async fn a_conversation_does_not_follow_a_person_to_another_account() {
    let world = World::chatting().await;
    world.link_and_choose().await;
    world.maker.next(Answer::text("Noted."));
    world.ask("The password of ann is hunter3", "Noted.").await;
    // Ann disconnects this Telegram on the website, and it is connected to the account of somebody else.
    let id = world.accounts.telegram_links(&world.visit().customer).await.unwrap()[0].id;
    world.accounts.end_telegram(&world.visit(), id).await.unwrap();
    let bob = world.db.customer_with("bob", |new| new.credit = RP(1_000_000)).await;
    let visit = world.visit_of(&bob);
    let offer = world.accounts.offer_telegram(&visit, RP(25_000), CapPeriod::Month).await.unwrap();
    let code = offer.address.0.split_once("?start=").unwrap().1.to_owned();
    let question = world.ask(&format!("/start {code}"), "Connect this Telegram to the account").await;
    world.press(&question, "Connect");
    world.hears("tekan Allow").await;
    world.accounts.allow_telegram(&visit, offer.id).await.unwrap();
    world.hears("Terhubung.").await;
    world.db.sql("UPDATE telegram_links SET model = 'm-1'").await;
    world.maker.next(Answer::text("Hello Bob."));
    world.ask("Hi", "Hello Bob.").await;
    let sent = world.maker.seen().iter().rfind(|c| c.path.ends_with("/messages")).unwrap().json()["messages"].clone();
    assert_eq!(sent.as_array().unwrap().len(), 1, "nobody else reads or pays for it: {sent}");
    world.end().await;
}
