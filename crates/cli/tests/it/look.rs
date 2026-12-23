//! Pictures of the screens, to be looked at: `BLANCE_LOOK=folder cargo test -- --ignored pictures`.

use blance_tiles::colour::Theme;

use crate::house::{House, Person};
use crate::photo::{drawing, photograph, screen};
use crate::terminal::{Terminal, person};

#[tokio::test]
#[ignore = "makes pictures for people"]
async fn pictures_of_the_commands() {
    let house = House::new().await;
    let mut pictures = Vec::new();
    let commands = [
        ("balance", "balance"),
        ("keys", "keys"),
        ("usage-model", "usage --by model"),
        ("usage-day", "usage"),
        ("requests", "requests -n 14"),
        ("models", "models"),
        ("help", "--help"),
        ("request", "request req_H1zUJ6rMj0G25m8q"),
        ("setup", "setup claude --print"),
        ("setup-list", "setup"),
        ("doctor", "doctor"),
        ("ask", "ask Cara hemat?"),
        ("whoami", "whoami"),
        ("key", "keys show batch-import"),
        ("manual", "man"),
        ("setup-codex", "setup codex --print --cap 50.000"),
        ("setup-opencode", "setup opencode --yes"),
        ("missing", "run claude"),
    ];
    for theme in Theme::BOTH {
        for width in [110, 44] {
            let mut person = Person::signed_in(&house).at_terminal(width);
            person.term.theme = theme;
            person.set("BLANCE_NO_UPDATE_CHECK", "1");
            for (name, words) in commands {
                let ran = person.run(words).await;
                let all = format!("$ blance {words}\n{}{}", ran.out, ran.err);
                let (parser, rows) = screen(&all, width);
                let shade = if theme == Theme::Dark { "dark" } else { "light" };
                pictures.push((format!("{name}-{width}-{shade}"), drawing(parser.screen(), rows, theme)));
            }
        }
    }
    photograph(&house.stand, pictures).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "makes pictures for people"]
async fn pictures_of_the_chat() {
    let house = House::new().await;
    let mut pictures = Vec::new();
    for (theme, shade, ground) in [(Theme::Dark, "dark", "15;0"), (Theme::Light, "light", "0;15")] {
        for (columns, rows) in [(110, 34), (44, 30)] {
            let mut person = person(&house);
            person.set("COLORFGBG", ground);
            let mut chat = Terminal::start(&person, &["chat"], columns, rows);
            let mut take = |chat: &Terminal, name: &str| {
                pictures.push((format!("chat-{name}-{columns}-{shade}"), chat.drawing(theme)));
            };
            chat.sees("Rp 202.268").await;
            chat.sees("lasts to Wednesday").await;
            take(&chat, "empty");
            chat.keys("Cara hemat?");
            chat.sees("at most").await;
            chat.keys("\r");
            chat.sees("Selesai").await;
            chat.keys("berapa harganya");
            chat.sees("at most").await;
            take(&chat, "answer");
            chat.keys("\u{f}");
            chat.sees("Type to search").await;
            take(&chat, "models");
            chat.keys("\u{1b}");
            chat.sees_no_more("Type to search").await;
            chat.keys("\u{1b}OP");
            chat.sees("Any key closes").await;
            take(&chat, "help");
            chat.keys("x\u{3}");
            assert_eq!(chat.ended().await, 0);
        }
    }
    photograph(&house.stand, pictures).await;
}
