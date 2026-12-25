//! The chat: the full screen in a real terminal, and line by line.

use axum::response::IntoResponse as _;
use blance_client::history::Said;
use blance_shapes::{ApiError, Code, RequestState};
use insta::assert_snapshot;

use crate::common::{error, facts, hang, json};
use crate::house::{House, Person, pieces};
use crate::terminal::{Terminal, person};

const ESC: &str = "\u{1b}";

/// The screen without what changes from run to run.
fn still(screen: &str) -> String {
    let lines = screen
        .lines()
        .map(|line| if line.contains(" in, ") { line.replace("0,1 s", "< 1 s") } else { line.to_owned() });
    lines.map(|line| line.trim_end().to_owned()).collect::<Vec<_>>().join("\n")
}

/// An answer that never ends by itself.
fn endless(house: &House) {
    house.stand.on("POST /v1/messages", |_| {
        let mut response = hang("text/event-stream", pieces("One two three"));
        response.headers_mut().insert("x-request-id", facts::REQUEST.parse().unwrap());
        response
    });
}

async fn open(house: &House, words: &[&str], columns: u16, rows: u16) -> Terminal {
    let person = person(house);
    let mut chat = Terminal::start(&person, words, columns, rows);
    chat.home = Some(person);
    chat.sees("Rp 202.268").await;
    chat
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_and_its_answer_with_the_cost() {
    let house = House::new().await;
    let mut chat = open(&house, &["chat"], 90, 34).await;
    chat.keys("Cara hemat?");
    chat.sees("at most").await;
    chat.keys("\r");
    chat.sees("312 out").await;
    chat.sees("this chat Rp 6,00").await;
    // The receipt says Rp 202.227; then the server is asked once more.
    chat.sees("Rp 202.268").await;
    assert_snapshot!(still(&chat.text()));
    chat.keys("\u{3}");
    assert_eq!(chat.ended().await, 0);
    // The last words may still be on their way from the terminal.
    chat.wrote("--resume 2").await;
    let raw = chat.raw();
    let end = raw.rsplit("\u{1b}[?1049l").next().unwrap();
    assert!(
        raw.contains("\u{1b}[?1049h")
            && end.contains("This chat has cost Rp 6,00. Go on with it:\r\n")
            && end.contains("blance chat --resume 2"),
        "{end:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_look_at_the_balance_that_took_too_long_does_not_cover_a_newer_one() {
    let house = House::new().await;
    let (let_go, wait) = tokio::sync::oneshot::channel::<()>();
    let wait = std::sync::Mutex::new(Some(wait));
    house.stand.once("GET /api/v1/floor", move |_| {
        let mut old: blance_shapes::Floor = crate::house::sample("floor");
        old.free_idr_micro += blance_money::Micros::rupiah(1_000_000);
        let (wait, body) = (wait.lock().unwrap().take().unwrap(), serde_json::to_vec(&old).unwrap());
        let late = futures_util::stream::once(async move {
            let _ = wait.await;
            Ok::<_, std::io::Error>(body)
        });
        ([("content-type", "application/json")], axum::body::Body::from_stream(late)).into_response()
    });
    let person = person(&house);
    let mut chat = Terminal::start(&person, &["chat"], 90, 30);
    chat.home = Some(person);
    chat.sees("Write a question").await;
    chat.keys("Cara hemat?\r");
    chat.sees("312 out").await;
    chat.sees("Rp 202.268").await;
    let_go.send(()).unwrap();
    for word in ["satu", "dua", "tiga"] {
        chat.keys(word);
        chat.sees(word).await;
    }
    assert!(chat.text().contains("Rp 202.268"), "{}", chat.text());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn on_a_narrow_terminal_the_balance_stays() {
    let house = House::new().await;
    let mut chat = open(&house, &["chat"], 44, 24).await;
    chat.keys("Cara hemat?\r");
    chat.sees("312 out").await;
    chat.sees("Rp 202.268").await;
    assert_snapshot!(still(&chat.text()));
    chat.resize(24, 12);
    chat.wait("the small screen", |text| text.lines().next().is_some_and(|line| line.trim() == "Rp 202.268")).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn escape_stops_the_answer_and_its_cost_is_found() {
    let house = House::new().await;
    endless(&house);
    house.stand.on(&format!("GET /api/v1/requests/{}", facts::REQUEST), |_| {
        json(200, &facts::receipt(facts::REQUEST, RequestState::Left))
    });
    let mut chat = open(&house, &["chat"], 90, 30).await;
    chat.keys("hi\r");
    chat.sees("One two three").await;
    chat.sees("Answering").await;
    chat.keys(ESC);
    chat.sees("Stopped. Rp 6,00").await;
    chat.sees_no_more("Answering").await;
    // Ctrl+C stops too, and only then ends the program.
    chat.keys("again\r");
    chat.sees("Answering").await;
    chat.keys("\u{3}");
    chat.sees_no_more("Answering").await;
    chat.keys("\u{3}");
    assert_eq!(chat.ended().await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failure_stands_in_the_conversation_and_the_question_can_be_sent_again() {
    let house = House::new().await;
    house.stand.once("POST /v1/messages", |_| error(&ApiError::new(Code::KeyCap)));
    let mut chat = open(&house, &["chat"], 90, 34).await;
    chat.keys("hi\r");
    chat.sees("This key has reached its cap.").await;
    chat.keys("/again\r");
    chat.sees("Selesai.").await;
    chat.sees_no_more("This key has reached its cap.").await;
    let asked = house.stand.seen("POST /v1/messages");
    assert_eq!(asked[1].json()["messages"].as_array().unwrap().len(), 1, "the question is there once");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pasted_text_is_not_sent_by_itself() {
    let house = House::new().await;
    let mut chat = open(&house, &["chat"], 90, 30).await;
    chat.keys("\u{1b}[200~first\r\nsecond\u{1b}[201~");
    chat.sees("second").await;
    assert!(house.stand.seen("POST /v1/messages").is_empty());
    // Alt+Enter is a new line, too.
    chat.keys("\u{1b}\rthird\r");
    chat.sees("Selesai.").await;
    assert_eq!(house.stand.seen("POST /v1/messages")[0].json()["messages"][0]["content"], "first\nsecond\nthird");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn models_files_and_earlier_conversations_are_chosen_on_the_screen() {
    let house = House::new().await;
    let person = person(&house);
    std::fs::write(person.home("note.txt"), "forty-two").unwrap();
    let mut chat = Terminal::start(&person, &["chat"], 90, 34);
    chat.sees("Rp 202.268").await;
    chat.keys("\u{f}");
    chat.sees("Type to search").await;
    chat.keys("sonnet\r");
    chat.sees_no_more("Type to search").await;
    chat.keys("/file note.txt\r");
    chat.sees("[note.txt]").await;
    chat.keys("What is in it?\r");
    chat.sees("Selesai.").await;
    let body = house.stand.seen("POST /v1/messages")[0].json();
    assert_eq!(body["model"], "claude-sonnet-5-6");
    assert!(body["messages"][0]["content"].to_string().contains("forty-two"));
    chat.keys("\u{e}");
    chat.sees("Write a question and press Enter").await;
    chat.keys("\u{12}");
    chat.sees("Earlier conversations").await;
    chat.keys("\r");
    chat.sees("What is in it?").await;
    chat.sees("Selesai.").await;
    chat.keys("/model nothing\r");
    chat.sees("There is no model \"nothing\".").await;
    chat.keys("/save talk.md\r");
    chat.sees("Wrote talk.md.").await;
    assert!(std::fs::read_to_string(person.home("talk.md")).unwrap().contains("What is in it?"));
    chat.keys("/what\r");
    chat.sees("There is no command /what.").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_window_does_not_keep_other_programs_from_its_conversation() {
    let house = House::new().await;
    let person = person(&house);
    let mut chat = Terminal::start(&person, &["chat"], 90, 34);
    chat.sees("Rp 202.268").await;
    chat.keys("one\r");
    chat.sees("312 out").await;
    let elsewhere = person.run("ask -c two").await;
    assert_eq!(elsewhere.code, 0, "{elsewhere:?}");
    assert_eq!(house.stand.seen("POST /v1/messages")[1].json()["messages"].as_array().unwrap().len(), 3);
    // Both go on from where they were, and nothing is lost.
    chat.keys("three\r");
    chat.wait("the second answer", |text| text.matches("312 out").count() == 2).await;
    let list = person.run("history --json").await.json();
    assert_eq!((list["data"].as_array().unwrap().len(), list["data"][0]["questions"].as_u64()), (1, Some(3)));
    let id = list["data"][0]["id"].as_str().unwrap().to_owned();
    person.run(&format!("history delete {id} --yes")).await.good();
    chat.keys("four\r");
    chat.wait("the third answer", |text| text.contains("four") && text.contains("312 out")).await;
    chat.sees("this chat Rp 17,99").await;
    let list = person.run("history --json").await.json();
    assert_eq!(list["data"][0]["title"], "four", "a conversation that was deleted stays deleted");
    chat.keys("\u{3}");
    chat.ended().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn while_an_answer_runs_its_conversation_is_in_use() {
    let house = House::new().await;
    endless(&house);
    let person = person(&house);
    let mut chat = Terminal::start(&person, &["chat"], 90, 34);
    chat.sees("Rp 202.268").await;
    chat.keys("one\r");
    chat.sees("One two three").await;
    for words in ["ask -c two", "chat -c"] {
        let ran = person.run(words).await;
        let wanted = "Error: This conversation is in use in another window.\nClose it there, or wait until its answer is finished.\n";
        assert_eq!((ran.code, ran.err.as_str()), (1, wanted));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_changed_question_takes_the_place_of_the_old_one() {
    let house = House::new().await;
    let person = person(&house);
    let mut chat = Terminal::start(&person, &["chat"], 90, 34);
    chat.sees("Rp 202.268").await;
    chat.keys("one\r");
    chat.sees("312 out").await;
    chat.keys("/edit\r");
    chat.sees_no_more("Selesai.").await;
    chat.keys(" two\r");
    chat.sees("312 out").await;
    let asked = house.stand.seen("POST /v1/messages");
    assert_eq!(asked[1].json()["messages"], serde_json::json!([{"role": "user", "content": "one two"}]));
    chat.keys("\u{3}");
    chat.ended().await;
    // Both are on the disk: nothing that was paid for is lost.
    let history =
        blance_client::history::History::new(&person.places(), None, std::sync::Arc::new(person.clock.clone()));
    let all = history.read(&history.find("").unwrap()).unwrap();
    assert_eq!(all.messages.iter().filter(|m| matches!(m.said, Said::Question { .. })).count(), 2);
    assert_eq!(all.branch(None).len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_text_stands_still_when_somebody_scrolls_up() {
    let house = House::new().await;
    let mut chat = open(&house, &["chat"], 60, 16).await;
    chat.keys("hi\r");
    chat.sees("312 out").await;
    chat.keys("\u{1b}[5~\u{1b}[5~");
    chat.sees("Tiga cara").await;
    chat.sees("There is more below").await;
    chat.keys(ESC);
    chat.sees("312 out").await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_closed_window_leaves_the_answer_on_the_disk_and_the_terminal_in_order() {
    let house = House::new().await;
    endless(&house);
    let person = person(&house);
    let mut chat = Terminal::start(&person, &["chat"], 90, 30);
    chat.sees("Rp 202.268").await;
    chat.keys("hi\r");
    chat.sees("One two three").await;
    chat.signal("-TERM");
    chat.ended().await;
    // The terminal is given back.
    chat.wrote("\u{1b}[?1049l").await;
    let history =
        blance_client::history::History::new(&person.places(), None, std::sync::Arc::new(person.clock.clone()));
    let all = history.read(&history.find("").unwrap()).unwrap();
    assert_eq!(all.messages[1].text, "One two three");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ctrl_c_stops_one_question_and_says_what_it_cost() {
    let house = House::new().await;
    endless(&house);
    house.stand.on(&format!("GET /api/v1/requests/{}", facts::REQUEST), |_| {
        json(200, &facts::receipt(facts::REQUEST, RequestState::Left))
    });
    let person = person(&house);
    let mut ask = Terminal::start(&person, &["ask", "hi"], 90, 30);
    ask.sees("One two three").await;
    ask.keys("\u{3}");
    assert_eq!(ask.ended().await, 130);
    ask.sees("Stopped after 3 words. You paid Rp 6,00 for them.").await;
}

#[tokio::test]
async fn line_by_line_every_command_and_cost_is_a_line() {
    let house = House::new().await;
    house
        .stand
        .on("POST /v1/messages", |_| crate::common::text(200, "text/event-stream", crate::house::answer("Halo.")));
    let mut person = Person::signed_in(&house);
    person.typed =
        "/help\nhi\n/model claude-sonnet-5-6\n/model x\nagain\n/cost\n/new\n/what\n/history\n/quit\nnever\n".into();
    let ran = person.run("chat --plain").await;
    assert_eq!(ran.out, "Halo.\nHalo.\n");
    let err = ran.err.replace("20261223-", "");
    assert_snapshot!(err);
    let asked = house.stand.seen("POST /v1/messages");
    assert_eq!((asked.len(), asked[1].json()["model"].as_str()), (2, Some("claude-sonnet-5-6")));
    assert_eq!(asked[1].json()["messages"].as_array().unwrap().len(), 3);
    assert_eq!(person.run("chat --json").await.code, 2);
}
