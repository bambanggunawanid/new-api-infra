//! Rules that must hold for any order of events, and the hard moments one by one.

use blance_money::Micros;
use blance_shapes::Balance;
use proptest::prelude::*;

use super::*;
use crate::engine::demo::{Demo, sample};
use crate::engine::{Command, Event};

fn act(state: &mut State, act: Act) -> Step {
    let now = state.now;
    state.take(now, Input::Act(act))
}

fn hear(state: &mut State, event: Event) -> Step {
    let now = state.now;
    state.take(now, Input::Engine(event))
}

/// A state that has heard everything the demo says at the start.
fn ready() -> State {
    let now = sample::moment();
    let mut state = State::new(now, Mint::new("t"));
    for event in Demo::new(now).due(std::time::Duration::ZERO) {
        hear(&mut state, event);
    }
    state
}

/// Types and sends a question from the empty field.
fn asked(state: &mut State, text: &str) -> (ConversationId, MessageId, Step) {
    act(state, Act::New);
    act(state, Act::Type { place: Place::New, text: text.into() });
    let step = act(state, Act::Send(Place::New));
    let c = state.current().unwrap();
    (c.id.clone(), c.last_answer().unwrap().id.clone(), step)
}

fn sent(step: &Step) -> Vec<&crate::engine::Ask> {
    step.iter()
        .filter_map(|e| match e {
            Effect::Engine(Command::Send(ask)) => Some(&**ask),
            _ => None,
        })
        .collect()
}

fn receipt(cost: i64) -> Receipt {
    Receipt { request: "req_1".into(), cost: Some(Micros::rupiah(cost)), input: 10, output: 20, millis: 900 }
}

#[test]
fn a_question_is_sent_once_and_the_field_is_empty_again() {
    let mut s = ready();
    let (id, answer, step) = asked(&mut s, "  Hello there\nsecond line ");
    let asks = sent(&step);
    assert_eq!(asks.len(), 1);
    assert_eq!(asks[0].answer, answer);
    assert_eq!(&*asks[0].parts[0].question, "Hello there\nsecond line");
    assert_eq!(s.conversations[&id].title, "Hello there");
    assert!(s.draft(&Place::New).unwrap().is_empty());
    // Pressing Enter again, or sending more while the answer runs, does nothing.
    assert!(sent(&act(&mut s, Act::Send(Place::New))).is_empty());
    let place = Place::Conversation(id);
    act(&mut s, Act::Type { place: place.clone(), text: "more".into() });
    assert!(sent(&act(&mut s, Act::Send(place.clone()))).is_empty());
    assert_eq!(s.draft(&place).unwrap().text, "more", "and nothing typed is lost");
}

#[test]
fn offline_keeps_the_question_and_never_sends_it_by_itself() {
    let mut s = ready();
    act(&mut s, Act::New);
    act(&mut s, Act::Type { place: Place::New, text: "wait for me".into() });
    hear(&mut s, Event::Online(false));
    assert!(sent(&act(&mut s, Act::Send(Place::New))).is_empty());
    let step = hear(&mut s, Event::Online(true));
    assert!(sent(&step).is_empty());
    assert_eq!(s.draft(&Place::New).unwrap().text, "wait for me");
    assert_eq!(sent(&act(&mut s, Act::Send(Place::New))).len(), 1);
}

#[test]
fn an_old_version_and_a_signed_out_computer_can_read_but_not_send() {
    let mut s = ready();
    let needed = Update { latest: "2.0.0".into(), needed: true, page: String::new() };
    hear(&mut s, Event::Update(Some(needed)));
    act(&mut s, Act::Type { place: Place::New, text: "x".into() });
    assert_eq!(s.blocked(), Some(Blocked::TooOld));
    assert!(sent(&act(&mut s, Act::Send(Place::New))).is_empty());
    hear(&mut s, Event::Update(None));
    hear(&mut s, Event::Session(Session::Ended));
    assert_eq!(s.blocked(), Some(Blocked::SignedOut));
    assert!(s.account.balance.is_none() && s.account.keys.is_empty() && s.account.floor.is_none());
    assert!(!s.conversations.is_empty(), "the conversations are still here");
}

#[test]
fn a_retry_keeps_the_first_answer_and_an_edit_keeps_the_first_question() {
    let mut s = ready();
    let (id, first, _) = asked(&mut s, "one");
    hear(&mut s, Event::Text { conversation: id.clone(), answer: first.clone(), piece: "first".into() });
    hear(
        &mut s,
        Event::Ended { conversation: id.clone(), answer: first.clone(), end: End::Finished, receipt: Some(receipt(5)) },
    );
    let step = act(&mut s, Act::Retry { conversation: id.clone(), answer: first });
    let ask = sent(&step)[0].clone();
    assert!(ask.question.is_none(), "the question is in the history already");
    let c = &s.conversations[&id];
    assert_eq!(c.place(c.message(&ask.answer).unwrap()), (2, 2));
    hear(
        &mut s,
        Event::Ended { conversation: id.clone(), answer: ask.answer, end: End::Finished, receipt: Some(receipt(7)) },
    );
    assert_eq!(s.conversations[&id].cost, Micros::rupiah(12), "both answers were paid for");

    let question = s.conversations[&id].path()[0].id.clone();
    act(&mut s, Act::Edit { conversation: id.clone(), question: question.clone() });
    let place = Place::Conversation(id.clone());
    assert_eq!(s.draft(&place).unwrap().text, "one");
    act(&mut s, Act::Type { place: place.clone(), text: "two".into() });
    let step = act(&mut s, Act::Send(place));
    assert_eq!(sent(&step)[0].parts.len(), 1, "the model does not see the old question");
    let c = &s.conversations[&id];
    assert_eq!(c.path()[0].text(), "two");
    assert_eq!(c.message(&question).unwrap().text(), "one");
    let shown = s.conversations[&id].path()[0].id.clone();
    act(&mut s, Act::Turn { conversation: id.clone(), message: shown, by: -1 });
    assert_eq!(s.conversations[&id].path()[0].text(), "one");
}

#[test]
fn giving_up_an_edit_brings_back_what_was_typed() {
    let mut s = ready();
    let id = ConversationId::new("cohort");
    act(&mut s, Act::Open(id.clone()));
    let messages = sample::conversations(s.now).into_iter().find(|c| c.id == id).unwrap().messages().to_vec();
    hear(&mut s, Event::Loaded { conversation: id.clone(), messages, read_only: false });
    let place = Place::Conversation(id);
    act(&mut s, Act::Type { place: place.clone(), text: "half a thought".into() });
    act(&mut s, Act::EditLast(place.clone()));
    assert!(s.draft(&place).unwrap().text.starts_with("How do I"));
    act(&mut s, Act::CancelEdit(place.clone()));
    assert_eq!(s.draft(&place).unwrap().text, "half a thought");
}

#[test]
fn a_shorter_answer_asks_for_less_than_the_balance() {
    let mut s = ready();
    let (id, answer, _) = asked(&mut s, "long please");
    let why = Refusal::Balance { balance: Micros::rupiah(1_200), most: Micros::rupiah(1_900) };
    hear(
        &mut s,
        Event::Ended { conversation: id.clone(), answer: answer.clone(), end: End::Refused(why), receipt: None },
    );
    let step = act(&mut s, Act::Shorter { conversation: id, answer });
    let longest = sent(&step)[0].longest.unwrap();
    assert_eq!(longest, 16_000 * 1_200 * 9 / (1_900 * 10));
}

#[test]
fn a_broken_connection_asks_what_it_cost_and_takes_the_answer_once() {
    let mut s = ready();
    let (id, answer, _) = asked(&mut s, "x");
    let step = hear(
        &mut s,
        Event::Ended { conversation: id.clone(), answer: answer.clone(), end: End::Broken, receipt: None },
    );
    let ask = Command::FindCost { conversation: id.clone(), answer: answer.clone() };
    assert!(step.contains(&Effect::Engine(ask)));
    for cost in [212, 999] {
        hear(&mut s, Event::Cost { conversation: id.clone(), answer: answer.clone(), receipt: receipt(cost) });
    }
    assert_eq!(s.conversations[&id].answer(&answer).unwrap().cost(), Some(Micros::rupiah(212)));
    assert_eq!(s.conversations[&id].cost, Micros::rupiah(212));
}

#[test]
fn a_deleted_conversation_can_come_back_until_the_timer_runs_out() {
    let mut s = ready();
    let id = ConversationId::new("invoice");
    let count = s.listed().len();
    let step = act(&mut s, Act::Delete(id.clone()));
    assert!(step.iter().any(|e| matches!(e, Effect::After(_, Timer::Delete(d)) if *d == id)));
    assert_eq!(s.listed().len(), count - 1);
    act(&mut s, Act::Undo(id.clone()));
    assert_eq!(s.listed().len(), count);
    let now = s.now;
    assert!(s.take(now, Input::Timer(Timer::Delete(id.clone()))).is_empty(), "undone: nothing is removed");
    act(&mut s, Act::Delete(id.clone()));
    let step = s.take(now, Input::Timer(Timer::Delete(id.clone())));
    assert_eq!(step, vec![Effect::Engine(Command::Delete(id))]);
}

#[test]
fn several_deleted_conversations_come_back_with_one_press() {
    let mut s = ready();
    let count = s.listed().len();
    let ids: Vec<ConversationId> = s.listed().iter().take(3).map(|c| c.id.clone()).collect();
    ids.iter().for_each(|id| drop(act(&mut s, Act::Delete(id.clone()))));
    assert_eq!(s.listed().len(), count - 3);
    act(&mut s, Act::UndoAll);
    assert_eq!(s.listed().len(), count);
    assert!(s.notice(|n| matches!(n, Notice::Deleted { .. })).is_none());
}

/// Every question pays for all earlier ones of its conversation, so the quick window does not go on with an old one.
#[test]
fn a_quick_window_that_is_opened_again_begins_a_new_conversation() {
    let mut s = ready();
    let ask = |s: &mut State, text: &str| {
        act(s, Act::QuickShown);
        act(s, Act::Type { place: Place::Quick, text: text.into() });
        act(s, Act::Send(Place::Quick));
        s.quick.conversation.clone().unwrap()
    };
    let first = ask(&mut s, "one");
    act(&mut s, Act::QuickHidden);
    act(&mut s, Act::QuickShown);
    assert_eq!(s.quick.conversation, Some(first.clone()), "its answer is still being written");
    let answer = s.conversations[&first].last_answer().unwrap().id.clone();
    let end = Event::Ended { conversation: first.clone(), answer, end: End::Finished, receipt: Some(receipt(3)) };
    hear(&mut s, end);
    act(&mut s, Act::QuickHidden);
    assert_ne!(ask(&mut s, "two"), first);
    assert!(s.conversations.contains_key(&first), "the old one stays in the list");
}

#[test]
fn a_low_balance_is_said_once_until_it_recovers() {
    let mut s = ready();
    let say = |s: &mut State, rupiah: i64| {
        let balance = Balance { balance_idr_micro: Micros::rupiah(rupiah), ..Balance::default() };
        let step = hear(s, Event::Balance(balance));
        step.iter().filter(|e| matches!(e, Effect::Announce(_))).count()
    };
    assert_eq!([say(&mut s, 4_000), say(&mut s, 3_900), say(&mut s, 90_000), say(&mut s, 3_000)], [1, 0, 0, 1]);
}

#[test]
fn a_chosen_key_that_is_gone_is_chosen_no_more() {
    let kept = |step: &Step| {
        step.iter().any(|e| matches!(e, Effect::Engine(Command::KeepSettings(settings)) if settings.key.is_none()))
    };
    let mut s = ready();
    let other = s.account.keys.iter().map(|k| k.id).find(|id| Some(*id) != s.account.own_key).unwrap();
    s.settings.key = Some(other);
    let (own, usable) = (s.account.own_key, s.account.usable.clone());
    // Everything is still there.
    let keys = s.account.keys.clone();
    assert!(!kept(&hear(&mut s, Event::Keys { keys: keys.clone(), own, usable: usable.clone() })));
    assert_eq!(s.settings.key, Some(other));
    let keys: Vec<_> = keys.into_iter().filter(|k| k.id != other).collect();
    assert!(kept(&hear(&mut s, Event::Keys { keys, own, usable })));
    // It ends with the sign-in, and not when the keychain is only locked at the start.
    s.settings.key = Some(other);
    assert!(kept(&hear(&mut s, Event::Session(Session::SignedOut))));
    s.settings.key = Some(other);
    assert!(!kept(&hear(&mut s, Event::Session(Session::Ended))));
}

#[test]
fn the_time_of_a_code_runs_down_until_nobody_waits_for_it() {
    let ticks = |step: &Step| step.contains(&Effect::After(std::time::Duration::from_secs(1), Timer::Tick));
    let mut s = ready();
    let until = s.now.plus(std::time::Duration::from_secs(2));
    let code = SignIn::Code { code: "KQ7M-2XWP".into(), page: "x".into(), until };
    assert!(ticks(&hear(&mut s, Event::SigningIn(Some(code)))));
    let now = s.now.plus(std::time::Duration::from_secs(1));
    assert!(ticks(&s.take(now, Input::Timer(Timer::Tick))));
    assert!(!ticks(&s.take(until, Input::Timer(Timer::Tick))), "it is over");
    assert!(!ticks(&hear(&mut s, Event::SigningIn(None))));
    assert!(!ticks(&s.take(now, Input::Timer(Timer::Tick))), "it was given up");
}

#[test]
fn links_lead_only_to_the_web_or_to_mail() {
    let mut s = ready();
    let mut opens =
        |link: &str| act(&mut s, Act::OpenLink(link.into())).iter().any(|e| matches!(e, Effect::OpenPage(_)));
    assert!(opens("https://example.com/a") && opens("mailto:a@b.example"));
    for bad in ["file:///etc/passwd", "javascript:alert(1)", "/app/keys", "#x", "smb://host/x"] {
        assert!(!opens(bad), "{bad}");
    }
}

#[test]
fn text_of_a_model_is_made_safe_even_when_a_sequence_is_cut() {
    let mut s = ready();
    let (id, answer, _) = asked(&mut s, "x");
    for piece in ["a\u{1b}", "[31mb\u{202e}", "c"] {
        hear(&mut s, Event::Text { conversation: id.clone(), answer: answer.clone(), piece: piece.into() });
    }
    assert_eq!(s.conversations[&id].answer(&answer).unwrap().text(), "abc");
}

#[test]
fn the_search_finds_names_commands_and_texts() {
    let mut s = ready();
    act(&mut s, Act::Show(Overlay::Palette));
    let step = act(&mut s, Act::Ask("retry".into()));
    assert!(step.contains(&Effect::Engine(Command::Search("retry".into()))));
    let hits = vec![Found { conversation: ConversationId::new("cohort"), snippet: "…retry…".into() }];
    hear(&mut s, Event::Found { words: "old words".into(), hits: hits.clone() });
    assert!(s.found.is_empty(), "an answer to older words is not shown");
    hear(&mut s, Event::Found { words: "retry".into(), hits });
    let palette = s.palette(false).unwrap();
    let titles: Vec<&str> = palette.items().map(|i| i.title.as_str()).collect();
    assert_eq!(titles, ["Retry policy for webhooks", "SQL: monthly cohort table"]);
    act(&mut s, Act::Ask("sett".into()));
    assert_eq!(s.palette(false).unwrap().items().next().unwrap().act, Act::Go(View::Settings));
}

/// One of the things the engine can say about the one answer of the property test.
#[derive(Clone, Debug)]
enum Word {
    Held(i64),
    Text(String),
    SoFar(i64),
    Ended(End, Option<i64>),
    Cost(i64),
    Stop,
    Loaded,
}

fn word() -> impl Strategy<Value = Word> {
    let end = prop_oneof![
        Just(End::Finished),
        Just(End::Stopped),
        Just(End::Broken),
        Just(End::Length),
        Just(End::Failed(Failure::Busy)),
        Just(End::Refused(Refusal::KeyStopped)),
    ];
    prop_oneof![
        (0i64..900).prop_map(Word::Held),
        "[a-z ]{0,5}".prop_map(Word::Text),
        (0i64..900).prop_map(Word::SoFar),
        (end, prop::option::of(1i64..900)).prop_map(|(e, r)| Word::Ended(e, r)),
        (1i64..900).prop_map(Word::Cost),
        Just(Word::Stop),
        Just(Word::Loaded),
    ]
}

proptest! {
    /// Whatever arrives in whatever order: one state for the answer, its end is final, its text only grows until then,
    /// and it is paid for at most once.
    #[test]
    fn any_order_of_events_leaves_one_state(words in prop::collection::vec(word(), 0..40)) {
        let mut s = ready();
        let (id, answer, _) = asked(&mut s, "x");
        let (mut ended, mut text): (Option<(End, String)>, String) = (None, String::new());
        for word in words {
            let (conversation, a) = (id.clone(), answer.clone());
            match word {
                Word::Held(n) => { hear(&mut s, Event::Held { conversation, answer: a, amount: Micros::rupiah(n) }); }
                Word::Text(piece) => {
                    if ended.is_none() { text.push_str(&piece); }
                    hear(&mut s, Event::Text { conversation, answer: a, piece });
                }
                Word::SoFar(n) => { hear(&mut s, Event::SoFar { conversation, answer: a, cost: Micros::rupiah(n) }); }
                Word::Ended(end, cost) => {
                    ended.get_or_insert((end.clone(), text.clone()));
                    hear(&mut s, Event::Ended { conversation, answer: a, end, receipt: cost.map(receipt) });
                }
                Word::Cost(n) => { hear(&mut s, Event::Cost { conversation, answer: a, receipt: receipt(n) }); }
                Word::Stop => { act(&mut s, Act::Stop(id.clone())); }
                Word::Loaded => {
                    // The file always knows an answer that has ended; a running one is only here.
                    let messages = s.conversations[&id].messages().iter()
                        .filter(|m| m.answer().is_none_or(|a| !a.is_running())).cloned().collect();
                    hear(&mut s, Event::Loaded { conversation, messages, read_only: false });
                }
            }
            let c = &s.conversations[&id];
            prop_assert_eq!(c.path().len(), 2);
            let now = c.answer(&answer).unwrap();
            prop_assert_eq!(now.text(), text.as_str());
            prop_assert_eq!(now.end().cloned(), ended.as_ref().map(|e| e.0.clone()));
            prop_assert_eq!(c.cost, now.cost().filter(|_| ended.is_some()).unwrap_or(Micros::ZERO));
            prop_assert_eq!(c.is_running(), ended.is_none());
        }
    }

    /// However the pieces are cut, the text is the same.
    #[test]
    fn any_cut_of_a_stream_gives_the_same_text(text in "\\PC{0,60}(\u{1b}\\[[0-9]{0,2}m)?\\PC{0,20}", cuts in prop::collection::vec(any::<prop::sample::Index>(), 0..12)) {
        let mut at: Vec<usize> = cuts.iter().map(|i| i.index(text.len() + 1)).filter(|i| text.is_char_boundary(*i)).collect();
        at.extend([0, text.len()]);
        at.sort_unstable();
        let mut answer = Answer::asked("m");
        at.windows(2).for_each(|w| answer.write(&text[w[0]..w[1]]));
        prop_assert_eq!(answer.text(), blance_markdown::clean(&text));
    }

    /// Any walk through the app keeps the list and the open conversation in step.
    #[test]
    fn any_walk_keeps_the_open_conversation_real(steps in prop::collection::vec((0usize..12, 0usize..9), 0..60)) {
        let mut s = ready();
        for (what, which) in steps {
            let id = s.listed().get(which).map(|c| c.id.clone());
            let step = match (what, id) {
                (0, Some(id)) => Act::Open(id),
                (1, Some(id)) => Act::Delete(id),
                (2, Some(id)) => Act::Archive(id),
                (3, Some(id)) => Act::Pin(id),
                (4, _) => Act::New,
                (5, _) => Act::OpenNext(1),
                (6, _) => Act::Type { place: s.place(), text: "x".into() },
                (7, _) => Act::Send(s.place()),
                (8, _) => Act::EditLast(s.place()),
                (9, _) => Act::Go(View::Home),
                (10, Some(id)) => Act::Undo(id),
                _ => Act::Close,
            };
            let effects = act(&mut s, step);
            let timers: Vec<Timer> = effects.iter().filter_map(|e| match e { Effect::After(_, t) => Some(t.clone()), _ => None }).collect();
            if which % 3 == 0 {
                for timer in timers { let now = s.now; s.take(now, Input::Timer(timer)); }
            }
            prop_assert!(s.open.is_none() || s.current().is_some());
            prop_assert!(s.conversations.values().filter(|c| c.is_running()).count() <= s.conversations.len());
        }
    }
}

#[test]
fn what_another_program_writes_is_taken_over_but_not_into_a_running_answer() {
    let mut s = ready();
    let (running, _, _) = asked(&mut s, "x");
    let head = |id: &str, title: &str| {
        let mut head = Conversation::new(ConversationId::new(id), title.into(), "m".into(), sample::moment());
        head.cost = Micros::rupiah(7);
        head.unload();
        head
    };
    let known = s.conversations.keys().find(|id| **id != running).unwrap().clone();
    let deleted = s.conversations.keys().find(|id| **id != running && **id != known).unwrap().clone();
    let heads = vec![head("new1", "New"), head(known.as_str(), "Changed"), head(running.as_str(), "Foreign")];
    hear(&mut s, Event::Heads { heads, gone: vec![deleted.clone(), running.clone()] });
    assert_eq!(s.conversations[&ConversationId::new("new1")].title, "New");
    let changed = &s.conversations[&known];
    assert_eq!((changed.title.as_str(), changed.cost, changed.loaded), ("Changed", Micros::rupiah(7), false));
    assert!(s.conversations[&running].is_running() && s.conversations[&running].title != "Foreign");
    assert!(!s.conversations.contains_key(&deleted));

    // The time for Undo runs: the file is still there, and the conversation must not come back by itself.
    act(&mut s, Act::Delete(known.clone()));
    s.conversations.remove(&known);
    hear(&mut s, Event::Heads { heads: vec![head(known.as_str(), "Again")], gone: Vec::new() });
    assert!(!s.conversations.contains_key(&known));

    // The open one is deleted by the other program: the field is empty and works.
    act(&mut s, Act::Open(ConversationId::new("new1")));
    hear(&mut s, Event::Heads { heads: Vec::new(), gone: vec![ConversationId::new("new1")] });
    assert_eq!(s.open, None);
}
