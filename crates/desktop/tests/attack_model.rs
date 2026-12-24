//! Attacks on the rules of the app without a window: every test here says one thing the specification asks for.

use std::time::Duration;

use blance_common::Ms;
use blance_desktop::engine::demo::{Demo, sample};
use blance_desktop::engine::{Command, Event};
use blance_desktop::model::{
    Act, Answer, ConversationId, Effect, End, FileRef, Input, Message, MessageId, Mint, Notice, Place, Receipt, Said,
    State, Step, Timer,
};
use blance_money::Micros;
use blance_shapes::KeyState;

fn act(state: &mut State, act: Act) -> Step {
    let now = state.now;
    state.take(now, Input::Act(act))
}

fn hear(state: &mut State, event: Event) -> Step {
    let now = state.now;
    state.take(now, Input::Engine(event))
}

fn ready() -> State {
    let now = sample::moment();
    let mut state = State::new(now, Mint::new("t"));
    for event in Demo::new(now).due(Duration::ZERO) {
        hear(&mut state, event);
    }
    state
}

fn asked(state: &mut State, text: &str) -> (ConversationId, MessageId) {
    act(state, Act::New);
    act(state, Act::Type { place: Place::New, text: text.into() });
    act(state, Act::Send(Place::New));
    let c = state.current().unwrap();
    (c.id.clone(), c.last_answer().unwrap().id.clone())
}

fn receipt(cost: Option<i64>) -> Receipt {
    Receipt { request: "req_1".into(), cost: cost.map(Micros::rupiah), input: 10, output: 20, millis: 900 }
}

fn end(state: &mut State, (conversation, answer): &(ConversationId, MessageId), end: End, cost: Option<i64>) -> Step {
    let (conversation, answer) = (conversation.clone(), answer.clone());
    hear(state, Event::Ended { conversation, answer, end, receipt: cost.map(|c| receipt(Some(c))) })
}

fn file(name: &str) -> FileRef {
    FileRef { name: name.into(), sha256: name.into(), bytes: 100, mime: "text/plain".into() }
}

/// Delete can be undone for 10 seconds (4.2), also when a second conversation is deleted meanwhile.
#[test]
fn two_deleted_conversations_can_both_come_back() {
    let mut state = ready();
    let ids: Vec<ConversationId> = state.listed().iter().take(2).map(|c| c.id.clone()).collect();
    for id in &ids {
        act(&mut state, Act::Delete(id.clone()));
    }
    let offered = |id: &ConversationId| {
        state.notices.iter().any(|n| matches!(&n.1, Notice::Deleted { conversation, .. } if conversation == id))
    };
    assert!(offered(&ids[1]));
    assert!(
        offered(&ids[0]),
        "Undo of the first conversation is gone after a moment, although its 10 seconds are not over"
    );
}

/// The secret of a key is shown only once, so nothing may take it away before the customer puts it away.
#[test]
fn a_second_new_key_does_not_take_away_the_secret_of_the_first() {
    let mut state = ready();
    let keys = sample::keys(state.now);
    for (key, secret) in keys.iter().zip(["sk-blc-first", "sk-blc-second"]) {
        hear(&mut state, Event::KeyMade { key: Box::new(key.clone()), secret: secret.into() });
    }
    let shown = |s: &str| state.notices.iter().any(|n| matches!(&n.1, Notice::KeySecret { secret, .. } if secret == s));
    assert!(shown("sk-blc-second"));
    assert!(shown("sk-blc-first"), "the first secret is lost for ever");
}

/// Secrets never appear in a debug print (90-standards 15.1).
#[test]
fn the_debug_print_of_a_new_key_hides_its_secret() {
    let notice = Notice::KeySecret { name: "a".into(), secret: "sk-blc-topsecret".into() };
    assert!(!format!("{notice:?}").contains("topsecret"), "{notice:?}");
    let state = ready();
    let key = Box::new(sample::keys(state.now).remove(0));
    let event = Event::KeyMade { key, secret: "sk-blc-topsecret".into() };
    assert!(!format!("{event:?}").contains("topsecret"));
}

/// Giving up an edit brings back everything that was in the field, not only the words.
#[test]
fn giving_up_an_edit_brings_back_the_files() {
    let mut state = ready();
    let at = asked(&mut state, "first");
    end(&mut state, &at, End::Finished, Some(10));
    let place = Place::Conversation(at.0.clone());
    act(&mut state, Act::Type { place: place.clone(), text: "look at this".into() });
    hear(&mut state, Event::Attached { place: place.clone(), file: file("a.txt") });
    let question = state.current().unwrap().last_question().unwrap().id.clone();
    act(&mut state, Act::Edit { conversation: at.0.clone(), question });
    act(&mut state, Act::CancelEdit(place.clone()));
    let draft = state.draft(&place).unwrap();
    assert_eq!(draft.text, "look at this");
    assert_eq!(draft.files.len(), 1, "the attached file is gone");
}

/// Up works in a field without words. A file that waits there is not thrown away when the edited question is sent.
#[test]
fn sending_an_edit_brings_back_the_files_that_waited() {
    let mut state = ready();
    let at = asked(&mut state, "first");
    end(&mut state, &at, End::Finished, Some(10));
    let place = Place::Conversation(at.0.clone());
    hear(&mut state, Event::Attached { place: place.clone(), file: file("a.txt") });
    act(&mut state, Act::EditLast(place.clone()));
    act(&mut state, Act::Type { place: place.clone(), text: "changed".into() });
    act(&mut state, Act::Send(place.clone()));
    assert_eq!(state.draft(&place).map(|d| d.files.len()), Some(1), "the attached file is gone");
}

/// `Continue` while nothing can be sent must do nothing: no words of the app may stand in the customer's draft.
#[test]
fn continue_while_offline_writes_nothing_into_the_field() {
    let mut state = ready();
    let at = asked(&mut state, "first");
    end(&mut state, &at, End::Broken, None);
    hear(&mut state, Event::Online(false));
    act(&mut state, Act::Continue(at.0.clone()));
    let text = state.draft(&Place::Conversation(at.0)).map(|d| d.text.clone()).unwrap_or_default();
    assert_eq!(text, "", "after coming back online, Send would pay for this");
}

/// Events may arrive in any order and more than once. A second `Loaded` (opened, left, opened again before the disk
/// answered) must not take away what was asked and answered in between.
#[test]
fn a_late_second_load_does_not_lose_a_new_answer() {
    let mut state = ready();
    let first = asked(&mut state, "first");
    end(&mut state, &first, End::Finished, Some(10));
    let (id, old): (ConversationId, Vec<Message>) = (first.0, state.current().unwrap().messages().to_vec());
    act(&mut state, Act::Open(id.clone()));
    let place = Place::Conversation(id.clone());
    act(&mut state, Act::Type { place: place.clone(), text: "new question".into() });
    act(&mut state, Act::Send(place));
    let answer = state.current().unwrap().last_answer().unwrap().id.clone();
    hear(&mut state, Event::Loaded { conversation: id.clone(), messages: old.clone(), read_only: false });
    let path = state.current().unwrap().path().iter().filter(|m| m.text() == "new question").count();
    assert_eq!(path, 1, "the question of the running answer is gone from the window");
    end(&mut state, &(id.clone(), answer.clone()), End::Finished, Some(10));
    hear(&mut state, Event::Loaded { conversation: id, messages: old, read_only: false });
    assert!(state.current().unwrap().message(&answer).is_some(), "a paid answer is gone from the window");
}

/// The cost of a broken answer arrives later. It counts also when the conversation was closed in the meantime.
#[test]
fn a_late_cost_counts_for_a_conversation_that_is_not_in_memory() {
    let mut state = ready();
    let at = asked(&mut state, "first");
    end(&mut state, &at, End::Broken, None);
    for n in 0..8 {
        let other = asked(&mut state, &format!("other {n}"));
        end(&mut state, &other, End::Finished, Some(1));
    }
    assert!(!state.conversations[&at.0].loaded, "forgotten by now");
    hear(&mut state, Event::Cost { conversation: at.0.clone(), answer: at.1.clone(), receipt: receipt(Some(212)) });
    assert_eq!(state.conversations[&at.0].cost, Micros::rupiah(212), "the list shows this conversation as free");
}

/// A notice that was put away stays away until something new has happened.
#[test]
fn a_cap_notice_that_was_put_away_does_not_come_back_with_the_same_key() {
    let mut state = ready();
    let own = sample::own_key();
    let mut key = state.account.key(own).unwrap().clone();
    key.state = KeyState::AtCap;
    key.version += 1;
    hear(&mut state, Event::Key(Box::new(key)));
    let notice = state.notices.iter().find(|n| matches!(n.1, Notice::CapReached { .. })).unwrap().1.clone();
    act(&mut state, Act::Dismiss(notice));
    // Going to Keys asks for the list again, and the list says the same as before.
    let (keys, usable) = (state.account.keys.clone(), state.account.usable.clone());
    hear(&mut state, Event::Keys { keys, own: Some(own), usable });
    assert!(
        !state.notices.iter().any(|n| matches!(n.1, Notice::CapReached { .. })),
        "it is told again, also by the system"
    );
}

/// A hidden conversation gets its text once a second. The quick window that was closed is hidden.
#[test]
fn a_closed_quick_window_is_not_watched_any_more() {
    let mut state = ready();
    act(&mut state, Act::Type { place: Place::Quick, text: "quick".into() });
    act(&mut state, Act::Send(Place::Quick));
    let quick = state.quick.conversation.clone().unwrap();
    let step = act(&mut state, Act::QuickHidden);
    let watched = step.iter().any(|e| matches!(e, Effect::Engine(Command::Watch(all)) if all.contains(&quick)));
    assert!(!watched, "its answer is still sent 30 times a second");
}

/// Text from files and from outside is made safe before it is shown (4.4), also in names and messages.
#[test]
fn hidden_characters_never_reach_a_notice_or_a_refusal() {
    let mut state = ready();
    hear(&mut state, Event::Trouble("safe\u{202e}txt.exe\u{1b}[2J".into()));
    let words: Vec<String> = state.notices.iter().map(|n| state.words().notice(&n.1)).collect();
    assert!(words.iter().all(|w| !w.contains(['\u{202e}', '\u{1b}'])), "{words:?}");
}

/// A name from a history file is as untrusted as its text.
#[test]
fn the_title_from_a_history_file_is_clean() {
    let c = blance_desktop::model::Conversation::new(
        ConversationId::new("x"),
        "Invoice\u{202e}fdp\u{1b}[31m\nsecond line".into(),
        "m".into(),
        Ms::new(0),
    );
    assert!(!c.title.contains(['\u{202e}', '\u{1b}', '\n']), "{:?}", c.title);
}

/// A key with a cap of nothing can never be used; the form must say so instead of making it.
#[test]
fn a_cap_of_nothing_is_not_an_amount() {
    assert!(blance_money::text::parse_rupiah("0").is_err());
}

/// After the delete timer nothing of a conversation comes back.
#[test]
fn a_deleted_conversation_stops_its_answer_and_stays_gone() {
    let mut state = ready();
    let at = asked(&mut state, "first");
    let step = act(&mut state, Act::Delete(at.0.clone()));
    assert!(step.iter().any(|e| matches!(e, Effect::Engine(Command::Stop { .. }))));
    let now = state.now;
    state.take(now, Input::Timer(Timer::Delete(at.0.clone())));
    end(&mut state, &at, End::Stopped, Some(3));
    assert!(!state.conversations.contains_key(&at.0));
}

/// Several megabytes of text with every kind of dirt go through the state in reasonable time.
#[test]
fn five_megabytes_in_small_pieces_stay_fast() {
    let mut state = ready();
    let at = asked(&mut state, "first");
    let start = std::time::Instant::now();
    for _ in 0..5_000 {
        let piece = "x".repeat(1_000) + "\u{1b}]0;title\u{7}";
        hear(&mut state, Event::Text { conversation: at.0.clone(), answer: at.1.clone(), piece });
    }
    let text = state.conversations[&at.0].answer(&at.1).unwrap().text().len();
    assert_eq!(text, 5_000_000);
    assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
}

/// An answer from the history that has no cost is not shown as finished without a word.
#[test]
fn an_answer_made_from_history_is_clean() {
    let a = Answer::from_history("m", "\u{1b}[31mred\u{202e}", End::Finished, None);
    let m = Message { id: MessageId::new("a"), parent: None, at: Ms::new(0), said: Said::Answer(a) };
    assert_eq!(m.text(), "red");
}
