//! The finished program at a real terminal, used by somebody who presses the wrong keys.

use crate::house::{House, Person, answer};
use crate::terminal::{Terminal, person};

async fn short() -> (House, Person) {
    let house = House::new().await;
    house.stand.on("POST /v1/messages", |_| crate::common::text(200, "text/event-stream", answer("The answer is 42.")));
    let person = person(&house);
    (house, person)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_raw_answer_of_one_line_stays_on_the_screen() {
    let (_house, person) = short().await;
    let mut run = Terminal::start(&person, &["ask", "--raw", "hi"], 80, 24);
    assert_eq!(run.ended().await, 0);
    run.sees("312 out").await;
    assert!(run.raw().contains("The answer is 42."), "it was written");
    assert!(run.text().contains("The answer is 42."), "and wiped away again:\n{}", run.text());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_of_the_plain_chat_stays_on_the_screen() {
    let (_house, person) = short().await;
    let mut chat = Terminal::start(&person, &["chat", "--plain"], 80, 24);
    chat.sees("You:").await;
    chat.keys("hi\r");
    chat.sees("312 out").await;
    assert!(chat.text().contains("The answer is 42."), "{}", chat.text());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ctrl_c_ends_the_plain_chat_after_an_answer_too() {
    let (_house, person) = short().await;
    let mut chat = Terminal::start(&person, &["chat", "--plain"], 80, 24);
    chat.sees("You:").await;
    chat.keys("hi\r");
    chat.sees("left").await;
    chat.wait("the next prompt", |text| text.matches("You:").count() == 2).await;
    chat.keys("\u{3}");
    let end = tokio::time::timeout(std::time::Duration::from_secs(3), chat.ended()).await;
    assert!(end.is_ok(), "three seconds later it still runs:\n{}", chat.text());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lines_that_were_pasted_into_the_plain_chat_are_one_question() {
    let (house, person) = short().await;
    let mut chat = Terminal::start(&person, &["chat", "--plain"], 80, 24);
    chat.sees("You:").await;
    chat.keys("Why does this fail?\rTraceback\r  File x.py\rValueError\r");
    chat.sees("312 out").await;
    chat.wait("the next prompt", |text| text.matches("You:").count() == 2).await;
    let asked = house.stand.seen("POST /v1/messages").len();
    assert_eq!(asked, 1, "one paste, and this many paid questions");
    // A terminal that marks what is pasted: without a line end the last line waits for Enter, as when it is typed.
    chat.wrote("\u{1b}[?2004h").await;
    chat.keys("\u{1b}[200~one\rtwo");
    chat.sees("two").await;
    chat.keys("\u{1b}[201~ three\r");
    chat.wait("the third prompt", |text| text.matches("You:").count() == 3).await;
    let asked = house.stand.seen("POST /v1/messages");
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[1].json()["messages"][2]["content"], "one\ntwo three");
    assert!(!chat.text().contains("200~"), "the marks are not shown:\n{}", chat.text());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_line_that_ends_with_a_backslash_goes_on() {
    let (house, person) = short().await;
    let mut chat = Terminal::start(&person, &["chat", "--plain"], 80, 24);
    chat.sees("You:").await;
    chat.keys("first\\\r");
    // Longer than lines of one paste are apart.
    chat.sees("  … ").await;
    chat.keys("second\r");
    chat.sees("312 out").await;
    assert_eq!(house.stand.seen("POST /v1/messages")[0].json()["messages"][0]["content"], "first\nsecond");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ctrl_c_at_a_hidden_key_is_a_stop_and_not_a_wrong_key() {
    let (house, person) = short().await;
    let mut info = serde_json::to_value(crate::common::facts::site_info(house.stand.port)).unwrap();
    info["clients"]["cli"] = serde_json::json!({"latest": "0.1.0", "minimum": "0.1.0"});
    house.stand.on("GET /.well-known/blance.json", move |_| crate::common::json(200, &info));
    let mut login = Terminal::start(&person, &["login", "--with-key"], 120, 24);
    login.sees("Paste the key").await;
    login.keys("\u{3}");
    let code = login.ended().await;
    assert!(code == 130 && !login.text().contains("not an API key"), "exit {code}:\n{}", login.text());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ctrl_u_clears_the_line_as_in_every_shell() {
    let (_house, person) = short().await;
    let mut chat = Terminal::start(&person, &["chat"], 90, 24);
    chat.sees("Rp 202.268").await;
    chat.keys("a wrong question");
    chat.sees("at most").await;
    chat.keys("\u{15}!");
    chat.sees("!").await;
    assert!(!chat.text().contains("a wrong"), "{}", chat.text());
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn closing_the_window_does_not_crash_the_chat() {
    use portable_pty::{CommandBuilder, PtySize, native_pty_system};
    use std::io::Read;
    let (_house, person) = short().await;
    let pair = native_pty_system().openpty(PtySize { rows: 24, cols: 80, pixel_width: 0, pixel_height: 0 }).unwrap();
    let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_blance"));
    command.env_clear();
    command.arg("chat");
    let usual = [("TERM", "xterm-256color"), ("LANG", "en_US.UTF-8"), ("NO_PROXY", "*")];
    let own = person.vars.iter().map(|(name, value)| (name.as_str(), value.as_str()));
    usual.into_iter().chain(own).for_each(|(name, value)| command.env(name, value));
    let mut child = pair.slave.spawn_command(command).unwrap();
    drop(pair.slave);
    let status = tokio::task::spawn_blocking(move || {
        let (mut from, mut all, mut piece) = (pair.master.try_clone_reader().unwrap(), Vec::new(), [0_u8; 8192]);
        while !String::from_utf8_lossy(&all).contains("202.268") {
            let count = from.read(&mut piece).unwrap();
            assert!(count > 0, "it ended by itself");
            all.extend_from_slice(&piece[..count]);
        }
        // Nobody holds the terminal any more, as when a window is closed.
        drop((from, pair.master));
        child.wait().unwrap()
    });
    let status = status.await.unwrap();
    assert_eq!((status.signal(), status.exit_code()), (None, 1), "it ended with {status}");
}
