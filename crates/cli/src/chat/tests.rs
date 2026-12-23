//! The screen from its state alone, at every size, and what keys do to it.

use blance_client::floor::Drawn;
use blance_common::{Ms, Zone};
use blance_money::Micros;
use blance_shapes::{Floor, ModelCard};
use blance_tiles::colour::Theme;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use serde_json::Value;

use super::keys::{Command, Wish};
use super::overlay::Overlay;
use super::state::{Chat, Message, Running};
use super::view::draw;
use crate::app::Cards;
use crate::fail::Failure;
use crate::screen::when::When;
use crate::talk::{Told, pick};

fn sample() -> Value {
    serde_json::from_str(include_str!("../../tests/data/sample.json")).unwrap()
}

fn chat() -> Chat {
    let all = sample();
    let list: Vec<ModelCard> = serde_json::from_value(all["models"].clone()).unwrap();
    let cards = Cards { list, priced: true };
    let when = When { zone: Zone::jakarta(), now: Ms::parse("2026-12-23T16:54:30+07:00").unwrap() };
    let floor: Floor = serde_json::from_value(all["floor"].clone()).unwrap();
    let mut chat = Chat::new(pick(&cards, None).unwrap(), cards, when.clone(), Theme::Dark);
    chat.balance = Some(Micros::rupiah(999_999_999));
    chat.drawn = Some(Drawn::new(&floor, &when.zone));
    chat.pictures = true;
    chat.key = Some(serde_json::from_value(all["keys"][0].clone()).unwrap());
    chat
}

fn screen(chat: &mut Chat, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| draw(frame, chat)).unwrap();
    let buffer = terminal.backend().buffer().clone();
    let rows = buffer.content.chunks(usize::from(width.max(1)));
    rows.map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>().trim_end().to_owned() + "\n").collect()
}

fn answered(chat: &mut Chat, text: &str) {
    chat.messages.push(Message::yours("A long question with 漢字 and a\ttab in it".into(), vec!["a.png".into()]));
    let mut answer = Message::answer("claude-haiku-5-5".into());
    answer.push(text);
    chat.messages.push(answer);
}

fn press(chat: &mut Chat, code: KeyCode, modifiers: KeyModifiers) -> Wish {
    chat.press(KeyEvent::new(code, modifiers))
}

#[test]
fn no_size_of_a_terminal_breaks_the_screen() {
    let mut chat = chat();
    for state in 0..5 {
        match state {
            1 => answered(&mut chat, "| a | b |\n|---|---|\n| 1 | 漢字漢字漢字 |\n\n```rust\nlet x = 1;\n```\n"),
            2 => {
                chat.running = Some(Running { since: chat.when.now, thinking: true });
                chat.top = Some(0);
            }
            3 => chat.overlay = Some(Overlay::Help),
            4 => chat.overlay = Some(Overlay::models(&chat.cards.list, true, "")),
            _ => {}
        }
        for (width, height) in (1..130).step_by(7).flat_map(|w| (1..45).step_by(4).map(move |h| (w, h))) {
            screen(&mut chat, width, height);
        }
    }
}

#[test]
fn the_balance_is_the_last_thing_that_goes() {
    let mut chat = chat();
    for width in (20..120).step_by(3) {
        let head = screen(&mut chat, width, 30).lines().next().unwrap().to_owned();
        assert!(head.contains("Rp 999.999.999"), "{width}: {head}");
    }
    let wide = screen(&mut chat, 110, 30);
    assert!(wide.contains("claude-haiku-5-5") && wide.contains("left") && wide.contains("this chat Rp 0"), "{wide}");
}

#[test]
fn an_answer_looks_the_same_while_it_arrives_and_after() {
    let text = "# Head\n\nSome *words* and `code`.\n\n- one\n- two\n\n```\nx = 1\n```\n";
    let mut chat = chat();
    answered(&mut chat, "");
    for piece in text.split_inclusive(' ') {
        chat.messages[1].push(piece);
        screen(&mut chat, 60, 40);
    }
    let arriving = screen(&mut chat, 60, 40);
    chat.messages[1].finish(&Told { stop: "end_turn".into(), cost: Some(Micros::ZERO), ..Told::default() });
    let after = screen(&mut chat, 60, 40);
    let same = |screen: &str| screen.lines().skip(3).take(12).map(str::to_owned).collect::<Vec<_>>();
    assert_eq!(same(&arriving), same(&after), "{arriving}\n{after}");
}

#[test]
fn a_failure_says_what_happened_and_what_to_do() {
    let mut chat = chat();
    answered(&mut chat, "Half an ans");
    let failure = Failure::failed("x", "The answer was cut off.").todo("Add credit: https://example.com/app/money");
    chat.finish(&Told { stop: "broken".into(), failure: Some(failure), ..Told::default() });
    let shown = screen(&mut chat, 80, 30);
    for part in ["Half an ans", "The answer was cut off.", "Add credit: https://", "What it cost is not known yet"] {
        assert!(shown.contains(part), "{part} in {shown}");
    }
}

#[test]
fn keys_do_what_the_help_says() {
    let mut chat = chat();
    let (none, ctrl, alt) = (KeyModifiers::NONE, KeyModifiers::CONTROL, KeyModifiers::ALT);
    assert_eq!(press(&mut chat, KeyCode::Enter, none), Wish::Nothing, "nothing to send");
    chat.paste("hi\u{1b}[31m");
    assert_eq!(press(&mut chat, KeyCode::Enter, alt), Wish::Nothing);
    assert_eq!(press(&mut chat, KeyCode::Char('x'), none), Wish::Nothing);
    assert_eq!(
        press(&mut chat, KeyCode::Enter, none),
        Wish::Send("hi\nx".into()),
        "without the codes that were pasted"
    );
    assert_eq!(press(&mut chat, KeyCode::Char('n'), ctrl), Wish::Do(Command::New));
    assert_eq!(press(&mut chat, KeyCode::Char('r'), ctrl), Wish::Do(Command::History));
    assert_eq!(press(&mut chat, KeyCode::Char('y'), ctrl), Wish::Nothing);
    assert!(chat.note.is_some(), "there is no code yet");
    answered(&mut chat, "```\nfirst\n```\n\n```\nlast\n```\n");
    assert_eq!(press(&mut chat, KeyCode::Char('y'), ctrl), Wish::Copy("last".into()));
    chat.running = Some(Running { since: chat.when.now, thinking: false });
    assert_eq!(press(&mut chat, KeyCode::Enter, none), Wish::Nothing, "one answer at a time");
    assert_eq!(press(&mut chat, KeyCode::Esc, none), Wish::Stop);
    assert_eq!(press(&mut chat, KeyCode::Char('c'), ctrl), Wish::Stop);
    chat.running = None;
    assert_eq!(press(&mut chat, KeyCode::Char('d'), ctrl), Wish::Nothing, "something is written");
    chat.set_input("");
    assert_eq!(press(&mut chat, KeyCode::Char('d'), ctrl), Wish::Quit);
    assert_eq!(press(&mut chat, KeyCode::Char('c'), ctrl), Wish::Quit);
}

#[test]
fn a_model_is_found_by_typing() {
    let mut chat = chat();
    chat.overlay = Some(Overlay::models(&chat.cards.list, true, ""));
    for letter in "gpt x".chars() {
        press(&mut chat, KeyCode::Char(letter), KeyModifiers::NONE);
    }
    assert!(screen(&mut chat, 90, 30).contains("Nothing fits."));
    press(&mut chat, KeyCode::Backspace, KeyModifiers::NONE);
    press(&mut chat, KeyCode::Down, KeyModifiers::NONE);
    let wish = press(&mut chat, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(wish, Wish::Do(Command::Model(Some("gpt-5-mini".into()))));
    chat.overlay = Some(Overlay::models(&chat.cards.list, true, ""));
    assert_eq!(press(&mut chat, KeyCode::Esc, KeyModifiers::NONE), Wish::Nothing);
    assert!(chat.overlay.is_none());
}
