use std::time::Duration;

use blance_testkit::{Fault, MockTelegram, TelegramTrouble, plain_client};
use serde_json::{Value, json};
use tokio::time::Instant;

const CHAT: i64 = 5_001;

async fn call_as(telegram: &MockTelegram, token: &str, method: &str, body: Value) -> (u16, Value) {
    let url = format!("{}/bot{token}/{method}", telegram.url());
    let answer = plain_client().post(url).json(&body).send().await.unwrap();
    (answer.status().as_u16(), answer.json().await.unwrap())
}

async fn call(telegram: &MockTelegram, method: &str, body: Value) -> (u16, Value) {
    call_as(telegram, telegram.token(), method, body).await
}

#[tokio::test]
async fn updates_come_through_the_long_poll_and_an_offset_confirms_them() {
    let telegram = MockTelegram::start().await;
    let start = Instant::now();
    let poll = async |body: Value| call(&telegram, "getUpdates", body).await.1["result"].as_array().unwrap().clone();
    assert!(poll(json!({"timeout": 0})).await.is_empty());
    let waiting = async { poll(json!({"timeout": 50, "allowed_updates": ["message"]})).await };
    let speaking = async {
        telegram.wait_for("getUpdates", 1).await;
        telegram.user_presses_stop(CHAT, 3); // not asked for
        telegram.user_says(CHAT, "/start abc")
    };
    let (updates, number) = tokio::join!(waiting, speaking);
    assert!(start.elapsed() < Duration::from_secs(5), "the poll returns as soon as there is something");
    assert_eq!(updates.len(), 1);
    let message = &updates[0]["message"];
    assert_eq!((message["text"].as_str(), message["message_id"].as_i64()), (Some("/start abc"), Some(number)));
    assert_eq!((&message["entities"][0]["length"], &message["from"]["language_code"]), (&json!(6), &json!("id")));
    // Without a confirmation everything comes again, in order.
    let again = poll(json!({"timeout": 0})).await;
    assert_eq!(again.len(), 2);
    let next = again[1]["update_id"].as_i64().unwrap();
    assert_eq!(poll(json!({"offset": next})).await.len(), 1);
    assert_eq!(poll(json!({"offset": next + 1})).await.len(), 0);
}

#[tokio::test]
async fn a_second_poller_gets_a_conflict_until_the_first_is_gone() {
    let telegram = MockTelegram::start().await;
    let first = plain_client().post(format!("{}/bot{}/getUpdates", telegram.url(), telegram.token()));
    let first = tokio::spawn(first.json(&json!({"timeout": 50})).send());
    let poll = telegram.server().wait_for(1).await;
    // The first call has taken its place once a second one is refused.
    blance_testkit::eventually(crate::SOON, async || call(&telegram, "getUpdates", json!({})).await.0 == 409).await;
    first.abort();
    poll.ended().await;
    blance_testkit::eventually(crate::SOON, async || call(&telegram, "getUpdates", json!({})).await.0 == 200).await;
}

#[tokio::test]
async fn the_token_is_checked_and_never_remembered() {
    let telegram = MockTelegram::start().await;
    let (status, answer) = call_as(&telegram, "1:wrong", "getMe", json!({})).await;
    assert_eq!((status, &answer["description"]), (401, &json!("Unauthorized")));
    assert_eq!(call(&telegram, "getMe", json!({})).await.1["result"]["username"], telegram.username());
    let ops = telegram.ops();
    assert_eq!(call_as(&telegram, ops.token(), "getMe", json!({})).await.1["result"]["username"], ops.username());
    let file = telegram.add_file("x");
    let url = format!("{}/file/bot{}/files/{file}", telegram.url(), telegram.token());
    plain_client().get(url).send().await.unwrap();
    let paths: Vec<String> = telegram.server().seen().into_iter().map(|call| call.path).collect();
    assert_eq!(paths[1], "/bot[token]/getMe");
    assert_eq!(paths[3], format!("/file/bot[token]/files/{file}"));
    let all = format!("{:?} {telegram:?} {:?}", telegram.server().seen(), telegram.all_calls());
    for token in [telegram.token(), ops.token(), "1:wrong"] {
        assert!(!all.contains(token) && !paths.iter().any(|path| path.contains(token)));
    }
    // The two bots are strangers to each other.
    telegram.user_says(CHAT, "hi");
    assert_eq!(call_as(&telegram, ops.token(), "sendMessage", json!({"chat_id": CHAT, "text": "x"})).await.0, 400);
}

#[tokio::test]
async fn the_documented_rules_are_enforced() {
    let telegram = MockTelegram::start().await;
    telegram.knows(CHAT);
    let ok = json!({"chat_id": CHAT, "text": "é".repeat(4_096), "reply_markup": {"inline_keyboard": [[{"text": "Pause", "callback_data": "k:pause:7fQ2"}]]}});
    assert_eq!(call(&telegram, "sendMessage", ok).await.0, 200);
    let block = |kind: &str, text: &str| json!({"blocks": [{"type": kind, "text": text}]});
    let many: Vec<Value> = (0..501).map(|_| json!({"type": "divider"})).collect();
    let button = |button: Value| json!({"chat_id": CHAT, "text": "x", "reply_markup": {"inline_keyboard": [[button]]}});
    for (method, body, words) in [
        ("sendMessage", json!({"chat_id": CHAT, "text": "x", "colour": 1}), "no field colour"),
        ("sendMessage", json!({"chat_id": "5001", "text": "x"}), "must be a number"),
        ("sendMessage", json!({"chat_id": 77, "text": "x"}), "chat not found"),
        ("sendMessage", json!({"chat_id": CHAT, "text": " "}), "message text is empty"),
        ("sendMessage", json!({"chat_id": CHAT, "text": "x".repeat(4_097)}), "message is too long"),
        ("sendMessage", button(json!({"text": "x", "callback_data": "é".repeat(33)})), "BUTTON_DATA_INVALID"),
        ("sendMessage", button(json!({"text": "x"})), "must do something"),
        ("sendMessage", button(json!({"text": "", "url": "https://x"})), "button text is empty"),
        ("sendRichMessage", json!({"chat_id": CHAT, "rich_message": {"html": "a", "markdown": "b"}}), "exactly one"),
        (
            "sendRichMessage",
            json!({"chat_id": CHAT, "rich_message": block("paragraph", &"x".repeat(32_769))}),
            "too long",
        ),
        ("sendRichMessage", json!({"chat_id": CHAT, "rich_message": {"blocks": many, "text": "x"}}), "empty"),
        (
            "sendRichMessage",
            json!({"chat_id": CHAT, "rich_message": block("thinking", "hm")}),
            "only allowed in drafts",
        ),
        ("sendRichMessageDraft", json!({"chat_id": CHAT, "rich_message": block("thinking", "hm")}), "draft_id"),
        ("sendMessageDraft", json!({"chat_id": CHAT, "draft_id": 0, "text": "x"}), "draft_id"),
        ("answerCallbackQuery", json!({"callback_query_id": "nobody"}), "query is too old"),
        ("answerCallbackQuery", json!({"callback_query_id": "x", "text": "x".repeat(201)}), "TOO_LONG"),
        ("setMyCommands", json!({"commands": [{"command": "Balance", "description": "x"}]}), "BOT_COMMAND_INVALID"),
        ("setMyCommands", json!({"commands": [{"command": "balance", "description": ""}]}), "DESCRIPTION_INVALID"),
        ("editMessageText", json!({"chat_id": CHAT, "message_id": 9_999, "text": "x"}), "message to edit not found"),
        ("deleteMessage", json!({"chat_id": CHAT, "message_id": 9_999}), "message to delete not found"),
        ("getFile", json!({"file_id": "nothing"}), "invalid file_id"),
    ] {
        let (status, answer) = call(&telegram, method, body).await;
        let text = answer["description"].as_str().unwrap();
        assert!(status == 400 && answer["ok"] == false && text.contains(words), "{method}: {status} {text}");
    }
    assert_eq!(call(&telegram, "sendMoney", json!({})).await.0, 404);
    let draft = json!({"chat_id": CHAT, "draft_id": 4, "can_stop": true, "rich_message": block("thinking", "hm")});
    assert_eq!(call(&telegram, "sendRichMessageDraft", draft).await.1["result"], true);
    assert_eq!(telegram.chat(CHAT).len(), 1, "a draft is not a message");
}

#[tokio::test]
async fn messages_buttons_edits_and_photos() {
    let telegram = MockTelegram::start().await;
    telegram.user_says_in(CHAT, "en", "hello");
    let keyboard = json!({"inline_keyboard": [[{"text": "Undo", "callback_data": "k:resume:7fQ2"}]]});
    let sent =
        call(&telegram, "sendMessage", json!({"chat_id": CHAT, "text": "Paused", "reply_markup": keyboard})).await.1;
    let number = sent["result"]["message_id"].as_i64().unwrap();
    let press = telegram.user_presses(CHAT, number, "k:resume:7fQ2");
    let updates = call(&telegram, "getUpdates", json!({"offset": 1_001})).await.1;
    let query = &updates["result"][0]["callback_query"];
    assert_eq!(
        (&query["id"], &query["data"], &query["message"]["text"]),
        (&json!(press), &json!("k:resume:7fQ2"), &json!("Paused"))
    );
    assert_eq!(
        call(&telegram, "answerCallbackQuery", json!({"callback_query_id": press, "text": "Done"})).await.0,
        200
    );
    assert_eq!(call(&telegram, "answerCallbackQuery", json!({"callback_query_id": press})).await.0, 400, "only once");

    let edit = json!({"chat_id": CHAT, "message_id": number, "text": "Running"});
    assert_eq!(call(&telegram, "editMessageText", edit.clone()).await.1["result"]["text"], "Running");
    let (status, answer) = call(&telegram, "editMessageText", edit).await;
    assert!(status == 400 && answer["description"].as_str().unwrap().contains("message is not modified"));
    let shown = telegram.chat(CHAT);
    assert!(shown.len() == 1 && shown[0]["text"] == "Running" && shown[0].get("reply_markup").is_none());

    let mut form = format!(
        "--cut\r\ncontent-disposition: form-data; name=\"chat_id\"\r\n\r\n{CHAT}\r\n--cut\r\ncontent-disposition: \
         form-data; name=\"caption\"\r\n\r\n123\r\n--cut\r\ncontent-disposition: form-data; name=\"photo\"; \
         filename=\"balance.png\"\r\ncontent-type: image/png\r\n\r\n"
    )
    .into_bytes();
    form.extend([7_u8; 900]);
    form.extend(b"\r\n--cut--\r\n");
    let url = format!("{}/bot{}/sendPhoto", telegram.url(), telegram.token());
    let send = plain_client().post(url).header("content-type", "multipart/form-data; boundary=cut").body(form).send();
    let answer: Value = send.await.unwrap().json().await.unwrap();
    assert_eq!((&answer["ok"], &answer["result"]["caption"]), (&json!(true), &json!("123")));
    let call_seen = &telegram.calls("sendPhoto")[0];
    assert!(call_seen.ok() && call_seen.files[0].0 == "photo" && call_seen.files[0].1.len() == 900);
    // A picture that Telegram already has is sent by its number.
    let again = json!({"chat_id": CHAT, "photo": answer["result"]["photo"][0]["file_id"]});
    assert_eq!(call(&telegram, "sendPhoto", again).await.0, 200);

    // The picture of a message is replaced together with its caption.
    let number = answer["result"]["message_id"].as_i64().unwrap();
    let edit = |media: &str| {
        let part = |name: &str, more: &str, value: &str| {
            format!("--cut\r\ncontent-disposition: form-data; name=\"{name}\"{more}\r\n\r\n{value}\r\n")
        };
        let media = format!(r#"{{"type":"photo","media":"{media}","caption":"456"}}"#);
        let (chat, number) = (CHAT.to_string(), number.to_string());
        let body = [
            part("chat_id", "", &chat),
            part("message_id", "", &number),
            part("media", "", &media),
            part("picture", "; filename=\"b.png\"", "png"),
            "--cut--\r\n".to_owned(),
        ];
        let url = format!("{}/bot{}/editMessageMedia", telegram.url(), telegram.token());
        plain_client().post(url).header("content-type", "multipart/form-data; boundary=cut").body(body.concat()).send()
    };
    assert_eq!(edit("attach://picture").await.unwrap().status(), 200);
    let shown = telegram.chat(CHAT).into_iter().find(|m| m["message_id"] == number).unwrap();
    assert_eq!(shown["caption"], "456");
    assert_ne!(shown["photo"], answer["result"]["photo"]);
    assert_eq!(edit("https://x.example/a.png").await.unwrap().status(), 400);
    assert_eq!(call(&telegram, "leaveChat", json!({"chat_id": CHAT})).await.0, 200);

    telegram.user_sends_photo(CHAT, vec![1_u8; 1_000], "What is this?");
    telegram.user_sends_document(CHAT, "a.pdf", "application/pdf", "%PDF-1.7");
    let updates = call(&telegram, "getUpdates", json!({"offset": 1_002})).await.1["result"].clone();
    let largest = &updates[0]["message"]["photo"][1];
    let file = call(&telegram, "getFile", json!({"file_id": largest["file_id"]})).await.1["result"].clone();
    let url = format!("{}/file/bot{}/{}", telegram.url(), telegram.token(), file["file_path"].as_str().unwrap());
    assert_eq!(plain_client().get(url).send().await.unwrap().bytes().await.unwrap().len(), 1_000);
    assert_eq!(updates[1]["message"]["document"]["mime_type"], "application/pdf");
    let large = telegram.add_file(vec![0_u8; (20 << 20) + 1]);
    assert_eq!(call(&telegram, "getFile", json!({"file_id": large})).await.0, 400);
}

#[tokio::test]
async fn blocks_limits_and_failures() {
    let telegram = MockTelegram::start().await;
    telegram.user_says(CHAT, "hi");
    let hello = || call(&telegram, "sendMessage", json!({"chat_id": CHAT, "text": "hello"}));
    telegram.user_blocks(CHAT);
    let (status, answer) = hello().await;
    assert_eq!((status, &answer["description"]), (403, &json!("Forbidden: bot was blocked by the user")));
    telegram.user_unblocks(CHAT);
    assert_eq!(hello().await.0, 200);
    let states = call(&telegram, "getUpdates", json!({"allowed_updates": ["my_chat_member"]})).await.1;
    assert_eq!(states["result"][0]["my_chat_member"]["new_chat_member"]["status"], "kicked");

    telegram.trouble("sendMessage", TelegramTrouble::TooMany(7));
    telegram.trouble("sendMessage", TelegramTrouble::Refuse(400, "Bad Request: can't parse entities".to_owned()));
    let (status, answer) = hello().await;
    assert_eq!((status, &answer["parameters"]["retry_after"], &answer["error_code"]), (429, &json!(7), &json!(429)));
    assert_eq!(hello().await.1["description"], "Bad Request: can't parse entities");
    // The message arrives although the bot does not learn it.
    let before = telegram.chat(CHAT).len();
    telegram.trouble("sendMessage", TelegramTrouble::Net(Fault::LoseAnswer));
    let url = format!("{}/bot{}/sendMessage", telegram.url(), telegram.token());
    let lost = plain_client().post(url).json(&json!({"chat_id": CHAT, "text": "lost"})).send().await;
    assert!(lost.is_err() && telegram.chat(CHAT).len() == before + 1);

    telegram.watch_the_pace();
    assert_eq!(hello().await.0, 200);
    let (status, answer) = hello().await;
    assert_eq!((status, &answer["parameters"]["retry_after"]), (429, &json!(1)));
    telegram.knows(CHAT + 1);
    assert_eq!(call(&telegram, "sendMessage", json!({"chat_id": CHAT + 1, "text": "x"})).await.0, 200, "another chat");
    assert_eq!(telegram.wait_for("sendMessage", 8).await.body["chat_id"], CHAT + 1);
}
