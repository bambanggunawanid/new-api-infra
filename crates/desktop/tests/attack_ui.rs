//! Attacks on the real windows without a display. Every test says one thing the specification asks for.

use std::time::{Duration, Instant};

use blance_desktop::engine::demo::{Demo, sample};
use blance_desktop::engine::{Command, Event};
use blance_desktop::model::{Act, ConversationId, End, MessageId, Overlay, Place, Receipt, Session, TEXT_SIZES, View};
use blance_desktop::ui::testing::{ANSWER, Bench};
use blance_money::Micros;
use gpui_kit::base::Root;
use gpui_kit::component::input::TextareaState;
use gpui_kit::test::{TestInput, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    App, AppContext as _, Bounds, ElementInputHandler, Entity, FocusHandle, Focusable as _, Role, ScrollDelta,
    TestAppContext, Window, WindowHandle, point, px, size,
};

const MAIN: &str = if cfg!(target_os = "macos") { "cmd" } else { "ctrl" };

struct Open<'a> {
    cx: &'a mut TestAppContext,
    window: WindowHandle<Root>,
    bench: Bench,
    field: Entity<TextareaState>,
    /// What F6 moves between, in the main window: the list and the conversation.
    stops: Option<(FocusHandle, FocusHandle)>,
}

impl<'a> Open<'a> {
    fn new(cx: &'a mut TestAppContext) -> Self {
        Self::with(Demo::new(sample::moment()), false, (1180.0, 860.0), cx)
    }

    fn quick(cx: &'a mut TestAppContext) -> Self {
        Self::with(Demo::new(sample::moment()), true, (680.0, 480.0), cx)
    }

    fn sized(wide: f32, high: f32, cx: &'a mut TestAppContext) -> Self {
        Self::with(Demo::new(sample::moment()), false, (wide, high), cx)
    }

    fn with(demo: Demo, quick: bool, (wide, high): (f32, f32), cx: &'a mut TestAppContext) -> Self {
        let bench = cx.update(|cx| Bench::new(demo, cx));
        cx.run_until_parked();
        let inside = bench.clone();
        let (mut field, mut stops) = (None, None);
        let (kept, held) = (&mut field, &mut stops);
        let window = cx.open_window(size(px(wide), px(high)), |window, cx| {
            if quick {
                let view = inside.quick(window, cx);
                *kept = Some(view.read(cx).composer.read(cx).text.clone());
                Root::new(view, window, cx)
            } else {
                let view = inside.main(window, cx);
                *kept = Some(view.read(cx).talk.read(cx).composer.read(cx).text.clone());
                *held = Some((view.read(cx).side.read(cx).list.clone(), view.read(cx).talk.read(cx).text.clone()));
                Root::new(view, window, cx)
            }
        });
        // As if a screen reader listened: then the toolkit ends the test when two things have the same name for it.
        gpui_kit::VisualTestContext::from_window(window.into(), cx).simulate_accessibility_activation();
        let mut open = Self { cx, window, bench, field: field.unwrap(), stops };
        open.settle();
        open
    }

    fn settle(&mut self) {
        self.cx.run_until_parked();
        self.draw(|_, _| {});
        self.cx.run_until_parked();
    }

    fn draw<R>(&mut self, act: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let out = self
            .cx
            .update_window(self.window.into(), |_, window, cx| {
                window.render_frame(cx);
                act(window, cx)
            })
            .expect("the window is open");
        self.cx.run_until_parked();
        out
    }

    fn click(&mut self, id: impl Into<gpui_kit::ElementId>) {
        let id = id.into();
        self.draw(|window, cx| window.click(id, cx));
    }

    fn press(&mut self, keys: &str) {
        let keys = keys.replace("mod", MAIN);
        self.draw(|window, cx| window.press(&keys, cx));
    }

    fn write(&mut self, text: &str) {
        self.draw(|window, cx| window.input(text, cx));
    }

    /// Letters that an input method has not finished yet.
    fn compose(&mut self, text: &str) {
        let field = self.field.clone();
        self.draw(|window, cx| {
            TestInput::new(ElementInputHandler::new(Bounds::default(), field), window)
                .compose_text(None, text, None, cx);
        });
    }

    fn pass(&mut self, time: Duration) {
        for _ in 0..time.as_millis() / 50 {
            self.cx.executor().advance_clock(Duration::from_millis(50));
            self.cx.run_until_parked();
        }
        self.settle();
    }

    fn label(&mut self, id: impl Into<gpui_kit::ElementId>) -> Option<String> {
        let id = id.into();
        self.draw(|window, _| window.try_find(id).and_then(|e| e.label().map(str::to_owned)))
    }

    fn has(&mut self, id: impl Into<gpui_kit::ElementId>) -> bool {
        let id = id.into();
        self.draw(|window, _| window.try_find(id).is_some())
    }

    /// Which of the three parts of F6 has the keyboard.
    fn part(&mut self) -> &'static str {
        let (field, stops) = (self.field.clone(), self.stops.clone());
        self.draw(|window, cx| {
            let (list, text) = stops.unwrap();
            if field.focus_handle(cx).contains_focused(window, cx) {
                "field"
            } else if list.contains_focused(window, cx) {
                "list"
            } else if text.contains_focused(window, cx) {
                "conversation"
            } else {
                "nothing"
            }
        })
    }

    fn act(&mut self, act: Act) {
        self.cx.update(|cx| self.bench.act(act, cx));
        self.settle();
    }

    fn hear(&mut self, event: Event) {
        self.cx.update(|cx| self.bench.hear(event, cx));
        self.settle();
    }

    fn state<R>(&mut self, read: impl FnOnce(&blance_desktop::model::State) -> R) -> R {
        self.cx.update(|cx| read(self.bench.state(cx)))
    }

    fn sent(&mut self) -> Vec<Command> {
        std::iter::from_fn(|| self.bench.sent.try_recv().ok()).collect()
    }

    fn asks(&mut self) -> usize {
        self.sent().iter().filter(|c| matches!(c, Command::Send(_))).count()
    }

    /// Asks something new and gives the ids of its answer.
    fn ask(&mut self, text: &str) -> (ConversationId, MessageId) {
        self.act(Act::New);
        self.act(Act::Type { place: Place::New, text: text.into() });
        self.act(Act::Send(Place::New));
        self.state(|s| {
            let c = s.current().unwrap();
            (c.id.clone(), c.last_answer().unwrap().id.clone())
        })
    }

    fn end(&mut self, at: &(ConversationId, MessageId), end: End) {
        let receipt =
            Some(Receipt { request: "req_1".into(), cost: Some(Micros::rupiah(12)), input: 1, output: 1, millis: 900 });
        self.hear(Event::Ended { conversation: at.0.clone(), answer: at.1.clone(), end, receipt });
    }
}

// --- Input methods -------------------------------------------------------------------------------------------------

/// 3.5: while input is being composed, Enter must not send.
#[gpui_kit::test]
fn enter_does_not_send_while_letters_are_composed(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.press("mod-n");
    app.compose("にほん");
    app.press("enter");
    assert_eq!(app.asks(), 0);
}

/// Escape belongs to the input method while it composes. It must not stop an answer that is being paid for.
#[gpui_kit::test]
fn escape_does_not_stop_the_answer_while_letters_are_composed(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.ask("sql index");
    app.pass(Duration::from_millis(1_000));
    app.compose("に");
    app.sent();
    app.press("escape");
    assert!(!app.sent().iter().any(|c| matches!(c, Command::Stop { .. })), "the answer was stopped");
}

// --- Shortcuts -----------------------------------------------------------------------------------------------------

/// Mod+F again must lead back to the words that stand in the field.
#[gpui_kit::test]
fn find_twice_keeps_words_and_hits_together(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.press("mod-1");
    app.press("mod-f");
    app.write("event");
    assert!(app.label("hits").unwrap().starts_with("1 of "));
    app.press("mod-f");
    let hits = app.label("hits").unwrap();
    // The field still shows "event". One more letter shows that: with an empty field the search would be for "s".
    app.write("s");
    let words = app.state(|s| s.finding.clone().unwrap().words);
    assert!(hits.starts_with("1 of ") || words == "s", "the field says {words:?} and the counter {hits:?}");
}

/// Mod+F from Home opens Find where nobody can see it, and takes the keyboard there.
#[gpui_kit::test]
fn find_outside_a_conversation_is_not_invisible(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.press("mod-1");
    app.act(Act::Go(View::Home));
    app.press("mod-f");
    let finding = app.state(|s| s.finding.is_some());
    let visible = app.has("hits");
    assert!(!finding || visible, "Find is open and nowhere to be seen");
}

/// F6 moves between list, conversation and field, also when the window is narrow and the list is folded away.
#[gpui_kit::test]
fn f6_goes_round_in_a_narrow_window(cx: &mut TestAppContext) {
    let mut app = Open::sized(760.0, 600.0, cx);
    app.press("mod-1");
    let mut seen = Vec::new();
    for _ in 0..4 {
        app.press("f6");
        seen.push(app.part());
    }
    assert!(seen.contains(&"conversation"), "F6 never reaches the conversation: {seen:?}");
}

/// On Home there is no conversation and no field. F6 must not leave the keyboard on something that is not there.
#[gpui_kit::test]
fn f6_on_home_stays_on_the_page(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.act(Act::Go(View::Home));
    let mut seen = Vec::new();
    for _ in 0..3 {
        app.press("f6");
        seen.push(app.part());
    }
    assert!(seen.contains(&"list") && !seen.contains(&"field"), "{seen:?}");
}

/// Mod+N in the quick window begins a new conversation. Otherwise every quick question pays for all earlier ones.
#[gpui_kit::test]
fn the_quick_window_can_begin_again(cx: &mut TestAppContext) {
    let mut app = Open::quick(cx);
    app.write("first");
    app.press("enter");
    app.pass(ANSWER);
    app.act(Act::QuickHidden);
    app.press("mod-n");
    app.write("second");
    app.press("enter");
    app.pass(Duration::from_millis(500));
    let parts: Vec<usize> = app
        .sent()
        .iter()
        .filter_map(|c| match c {
            Command::Send(ask) => Some(ask.parts.len()),
            _ => None,
        })
        .collect();
    assert_eq!(parts, [1, 1], "the second quick question carries the first one along");
}

/// Every shortcut of 3.5 does its work from the field and from Home.
#[gpui_kit::test]
fn every_shortcut_does_its_work(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    for view in [View::Chat, View::Home, View::Keys, View::Settings] {
        let from = |app: &mut Open| {
            app.act(Act::Close);
            app.act(Act::Open(ConversationId::new("retry")));
            app.act(Act::Go(view));
        };
        from(&mut app);
        app.press("mod-k");
        assert_eq!(app.state(|s| s.overlay.clone()), Some(Overlay::Palette), "{view:?} K");
        app.press("escape");
        assert_eq!(app.state(|s| s.overlay.clone()), None, "{view:?} Esc");
        from(&mut app);
        app.press("mod-/");
        assert_eq!(app.state(|s| s.overlay.clone()), Some(Overlay::Shortcuts), "{view:?} /");
        app.press("escape");
        assert_eq!(app.state(|s| s.overlay.clone()), None, "{view:?} Esc closes the list of shortcuts");
        from(&mut app);
        app.press("mod-shift-m");
        assert!(matches!(app.state(|s| s.overlay.clone()), Some(Overlay::Models(_))), "{view:?} Shift M");
        from(&mut app);
        app.press("mod-,");
        assert_eq!(app.state(|s| s.view), View::Settings, "{view:?} ,");
        from(&mut app);
        app.press("mod-2");
        assert_eq!(app.state(|s| s.view), View::Chat, "{view:?} 2");
        from(&mut app);
        let before = app.state(|s| s.open.clone());
        app.press("ctrl-tab");
        assert_ne!(app.state(|s| s.open.clone()), before, "{view:?} Ctrl Tab");
        from(&mut app);
        app.press("mod-shift-c");
        assert!(!app.cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default().is_empty());
        from(&mut app);
        app.press("mod-shift-k");
        let size = app.state(|s| s.settings.text_size);
        app.press("mod-=");
        assert!(app.state(|s| s.settings.text_size) > size, "{view:?} =");
        app.press("mod--");
        assert_eq!(app.state(|s| s.settings.text_size), size, "{view:?} -");
        app.press("mod--");
        app.press("mod-0");
        assert_eq!(app.state(|s| s.settings.text_size), 100, "{view:?} 0");
        let looks = app.state(|s| s.settings.looks);
        app.press("mod-shift-l");
        assert_ne!(app.state(|s| s.settings.looks), looks, "{view:?} Shift L");
        app.press("mod-shift-l");
        from(&mut app);
        app.press("mod-shift-a");
        assert!(app.cx.did_prompt_for_paths(), "{view:?} Shift A");
        app.cx.simulate_path_prompt_response(|_| None);
        from(&mut app);
        app.press("f6");
        app.press("mod-n");
        assert_eq!(app.state(|s| (s.view, s.open.clone())), (View::Chat, None), "{view:?} N after F6");
    }
}

// --- Without a mouse ------------------------------------------------------------------------------------------------

/// The two questions that have no field must be answerable with the keyboard.
#[gpui_kit::test]
fn sign_out_and_delete_all_work_with_tab_and_enter(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    let mut wrong = Vec::new();
    for (overlay, wanted) in [(Overlay::SignOut, Command::SignOut), (Overlay::DeleteAll, Command::DeleteAll)] {
        let mut seen = Vec::new();
        for tabs in 0..5 {
            app.act(Act::Go(View::Settings));
            app.act(Act::Show(overlay.clone()));
            app.sent();
            (0..tabs).for_each(|_| app.press("tab"));
            app.press("enter");
            let done = app.sent().contains(&wanted);
            let open = app.state(|s| s.overlay == Some(overlay.clone()));
            seen.push(if done {
                "does it"
            } else if open {
                "nothing"
            } else {
                "closes"
            });
            app.act(Act::Close);
        }
        if !seen.contains(&"does it") || seen[0] == "does it" {
            wrong.push(format!("{overlay:?}, Enter after 0, 1, 2.. times Tab: {seen:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// In a list the arrow keys move; one Tab for each of 5.000 conversations is no way.
#[gpui_kit::test]
fn the_arrow_keys_move_in_the_list_of_conversations(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.press("f6");
    assert_eq!(app.part(), "list");
    app.press("tab");
    app.press("down");
    app.press("enter");
    let open = app.state(|s| s.listed().iter().position(|c| Some(&c.id) == s.open.as_ref()));
    assert_eq!(open, Some(1), "Down does nothing");
}

/// Tab reaches the conversations that are below the visible part.
#[gpui_kit::test]
fn tab_goes_on_below_the_visible_part_of_the_list(cx: &mut TestAppContext) {
    let mut app = Open::with(Demo::crowded(sample::moment(), 100), false, (1180.0, 860.0), cx);
    app.press("f6");
    for n in 1..=40 {
        app.press("tab");
        assert_eq!(app.part(), "list", "step {n} leaves the list of 100");
    }
}

// --- Names, roles, states -------------------------------------------------------------------------------------------

/// Each control has role, name and state: a Send that cannot send says so.
#[gpui_kit::test]
fn send_says_when_it_cannot_send(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.press("mod-n");
    let off = app.draw(|window, _| window.find("send").disabled());
    assert_eq!(off, Some(true), "nothing is typed");
}

/// The button that opens a row of Keys says whether the row is open.
#[gpui_kit::test]
fn an_open_key_says_that_it_is_open(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.act(Act::Go(View::Keys));
    app.click(("open-key", 0usize));
    let (open, closed) = app
        .draw(|window, _| (window.find(("open-key", 0usize)).expanded(), window.find(("open-key", 1usize)).expanded()));
    assert_eq!((open, closed), (Some(true), Some(false)));
}

/// Five buttons called "Change" say nothing to somebody who hears them one after another.
#[gpui_kit::test]
fn buttons_in_a_list_say_what_they_belong_to(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.act(Act::Go(View::Keys));
    let names: Vec<String> = app.draw(|window, _| {
        (0..3usize).map(|n| window.find(("open-key", n)).label().unwrap_or_default().to_owned()).collect()
    });
    assert!(names[0] != names[1], "{names:?}");
}

/// The meter is a meter with a number, conversations are a list, answers are articles, the field has a name.
#[gpui_kit::test]
fn the_tree_has_the_roles_of_the_specification(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.press("mod-1");
    app.draw(|window, _| {
        let cap = window.find("cap");
        assert_eq!(cap.role(), Some(Role::Meter));
        assert!(cap.numeric_value().is_some());
        assert_eq!(window.find("conversations").role(), Some(Role::List));
        assert_eq!(window.find(("answer", 1usize)).role(), Some(Role::Article));
    });
}

// --- States ---------------------------------------------------------------------------------------------------------

/// 4.2: a history that cannot be written opens read-only with a message. Send must not look ready and do nothing.
#[gpui_kit::test]
fn a_read_only_conversation_says_why_it_cannot_go_on(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.press("mod-1");
    let (conversation, messages) = app.state(|s| {
        let c = s.current().unwrap();
        (c.id.clone(), c.messages().to_vec())
    });
    app.hear(Event::Loaded { conversation, messages, read_only: true });
    app.write("go on");
    app.press("enter");
    assert_eq!(app.asks(), 0);
    assert!(app.label("blocked").is_some(), "Send does nothing and nothing says why");
}

/// Retry while offline costs nothing and does nothing. Then the button must not be offered as if it worked.
#[gpui_kit::test]
fn retry_is_not_offered_while_nothing_can_be_sent(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.press("mod-1");
    app.hear(Event::Online(false));
    let offered = app.draw(|window, _| {
        let retry = window.elements().into_iter().find(|e| format!("{:?}", e.path().last()).contains("retry"));
        retry.is_some_and(|e| e.disabled() != Some(true))
    });
    assert!(!offered, "Retry is there, and pressing it does nothing without a word");
}

/// After credit was added or the cap was raised, the refused question can be asked again with one press.
#[gpui_kit::test]
fn a_refused_question_can_be_asked_again(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.ask("demo cap");
    app.pass(Duration::from_millis(600));
    assert!(app.has(("trouble", 1usize)));
    let mut key = app.state(|s| s.spending_key().unwrap().clone());
    key.state = blance_shapes::KeyState::Working;
    key.cap_idr_micro = Micros::rupiah(200_000);
    key.left_idr_micro = Micros::rupiah(150_000);
    key.version += 1;
    app.hear(Event::Key(Box::new(key)));
    let labels: Vec<String> = app.draw(|window, _| {
        window.find_all_by_role(Role::Button).iter().filter_map(|e| e.label().map(str::to_owned)).collect()
    });
    assert!(labels.iter().any(|l| l == "Try again" || l == "Retry"), "{labels:?}");
}

/// The panel for the model of the quick window belongs to the quick window.
#[gpui_kit::test]
fn a_panel_of_the_quick_window_does_not_open_in_the_main_window(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.act(Act::Show(Overlay::Models(Place::Quick)));
    assert!(!app.has("panel"), "both windows show it, and the main window cannot be used");
}

/// A panel of the main window leaves the keyboard of the quick window alone.
#[gpui_kit::test]
fn a_panel_of_the_main_window_does_not_take_the_keyboard_of_the_quick_window(cx: &mut TestAppContext) {
    let mut app = Open::quick(cx);
    app.act(Act::Show(Overlay::Palette));
    app.write("hello");
    let typed = app.state(|s| s.draft(&Place::Quick).map(|d| d.text.clone()).unwrap_or_default());
    assert_eq!(typed, "hello", "the letters went to a panel that cannot be seen");
}

/// Reading the beginning while the rest arrives: the quick window must not pull the text away.
#[gpui_kit::test]
fn the_quick_window_lets_you_read_while_it_writes(cx: &mut TestAppContext) {
    let mut app = Open::quick(cx);
    app.write("sql index demo long");
    app.press("enter");
    app.pass(Duration::from_millis(2_200));
    app.draw(|window, cx| {
        window.scroll(("answer", 0usize), ScrollDelta::Pixels(point(px(0.0), px(4_000.0))), cx);
    });
    app.settle();
    let top = |app: &mut Open| app.draw(|window, _| window.find(("answer", 0usize)).bounds().origin.y);
    let before = top(&mut app);
    app.pass(Duration::from_millis(400));
    let after = top(&mut app);
    assert!(app.state(|s| s.running()) > 0, "still writing");
    assert_eq!(before, after, "the text jumped to its end");
}

/// The same in the main window.
#[gpui_kit::test]
fn the_main_window_lets_you_read_while_it_writes(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.ask("sql index demo long");
    app.pass(Duration::from_millis(2_600));
    app.draw(|window, cx| {
        window.scroll(("answer", 1usize), ScrollDelta::Pixels(point(px(0.0), px(300.0))), cx);
    });
    app.settle();
    let top = |app: &mut Open| app.draw(|window, _| window.find(("answer", 1usize)).bounds().origin.y);
    let before = top(&mut app);
    app.pass(Duration::from_millis(400));
    assert!(app.state(|s| s.running()) > 0, "still writing");
    assert_eq!(before, top(&mut app), "the text jumped");
}

/// Four conversations at once, seen and unseen: each answer is exactly what the same question gives alone.
#[gpui_kit::test]
fn answers_at_the_same_time_never_mix(cx: &mut TestAppContext) {
    let questions = ["sql index demo long", "Should the cap be on the key?", "webhook retry", "sql index demo long"];
    let mut app = Open::new(cx);
    let mut alone = Vec::new();
    for q in questions {
        let at = app.ask(q);
        app.pass(Duration::from_secs(30));
        alone.push(app.state(|s| s.conversations[&at.0].answer(&at.1).unwrap().text().to_owned()));
    }
    let ids: Vec<_> = questions.iter().map(|q| app.ask(q)).collect();
    for n in 0..60usize {
        app.act(Act::Open(ids[n % 4].0.clone()));
        app.pass(Duration::from_millis(250));
    }
    app.pass(Duration::from_secs(20));
    for (at, text) in ids.iter().zip(&alone) {
        let got = app.state(|s| {
            let c = &s.conversations[&at.0];
            (c.loaded, c.answer(&at.1).map(|a| a.text().to_owned()))
        });
        assert_eq!(got.1.as_ref(), Some(text));
    }
}

/// A draft stays with its conversation while others are opened, also without a connection and signed out.
#[gpui_kit::test]
fn drafts_stay_where_they_were_written(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.press("mod-1");
    app.act(Act::Type { place: Place::Conversation(ConversationId::new("retry")), text: String::new() });
    app.press("mod-2");
    app.press("mod-1");
    app.write("for one");
    app.press("mod-2");
    app.write("for two");
    app.press("mod-n");
    app.write("for new");
    app.hear(Event::Online(false));
    app.hear(Event::Session(Session::Ended));
    for (keys, text) in [("mod-1", "for one"), ("mod-2", "for two"), ("mod-n", "for new")] {
        app.press(keys);
        let field = app.field.clone();
        let shown = app.draw(|_, cx| field.read(cx).value().to_string());
        assert_eq!(shown, text, "{keys}");
    }
    app.pass(Duration::from_secs(3));
    let kept = app.sent().iter().filter(|c| matches!(c, Command::KeepDraft { .. })).count();
    assert_eq!(kept, 3);
}

// --- Hostile answers ------------------------------------------------------------------------------------------------

/// A picture inside a line of text is replaced by a placeholder with its host and a way to open it, like one alone.
#[gpui_kit::test]
fn a_picture_inside_a_sentence_has_a_placeholder(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    let at = app.ask("x");
    app.pass(Duration::from_millis(300));
    let piece = "See ![a](https://evil.example/p.png?q=secret) here.\n\n".to_owned();
    app.hear(Event::Text { conversation: at.0, answer: at.1, piece });
    app.pass(Duration::from_millis(300));
    let found = app.draw(|window, _| window.elements().iter().any(|e| format!("{:?}", e.path()).contains("picture-")));
    assert!(found, "nothing says that there was a picture");
}

/// Texts that no model should write, and that one can be talked into writing.
fn dirt() -> Vec<(&'static str, String)> {
    let deep = |open: &str, n: usize| open.repeat(n) + "x";
    vec![
        ("quotes in quotes, 100", deep("> ", 100)),
        ("quotes in quotes, 500", deep("> ", 500)),
        ("quotes in quotes, 3.000", deep("> ", 3_000)),
        ("lists in lists, 100", deep("- ", 100)),
        ("lists in lists, 500", deep("- ", 500)),
        ("lists in lists, 2.000", deep("- ", 2_000)),
        ("numbers in numbers, 1.500", deep("1. ", 1_500)),
        ("open brackets", deep("[", 5_000)),
        ("open pictures", deep("![", 3_000)),
        ("stars and lines", deep("*", 9_999) + &deep("_", 9_999)),
        ("strong in strong", "**a _b ".repeat(500) + &"_ **".repeat(500)),
        ("back ticks", deep("`", 7_777)),
        ("a table of 4.000 columns", "|".repeat(4_000) + "\n" + &"|-".repeat(4_000) + "|\n" + &"|x".repeat(4_000)),
        ("a table of 3.000 rows", "| a |\n|---|\n".to_owned() + &"| b |\n".repeat(3_000)),
        ("fences in fences", "```\n".to_owned() + &"~~~\n".repeat(500)),
        ("html", "<div>".repeat(3_000)),
        ("entities", "&#x0;&#xD800;&#x202E;&zwj;".repeat(200)),
        ("escape sequences", "\u{1b}]8;;https://evil.example\u{7}x\u{1b}]8;;\u{7}\u{1b}[2J\u{9b}31m".repeat(100)),
        ("marks on letters", "a\u{300}".repeat(5_000)),
        ("one letter with 10.000 marks", "a".to_owned() + &"\u{300}".repeat(10_000)),
        ("joined pictures", "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}".repeat(2_000)),
        ("links", "[x](javascript:alert(1)) [y](FILE:///etc/passwd) <file:///x> [z]: javascript:x\n[z]".into()),
        ("formula", "$$\\frac{".repeat(500)),
        ("notes", "[^1]\n\n[^1]: [^1]\n".repeat(300)),
        ("titles", deep("# ", 3_000)),
        ("right to left", "\u{5d0}\u{5d1}".repeat(3_000) + "abc"),
    ]
}

/// One of them, in a process of its own: what goes wrong here can end the whole program.
#[gpui_kit::test]
fn one_piece_of_dirt(cx: &mut TestAppContext) {
    let Some(n) = std::env::var("DIRT").ok().and_then(|n| n.parse::<usize>().ok()) else { return };
    let (_, text) = dirt().swap_remove(n);
    let mut app = Open::new(cx);
    let at = app.ask("x");
    app.pass(Duration::from_millis(300));
    app.hear(Event::Text { conversation: at.0.clone(), answer: at.1.clone(), piece: text });
    app.pass(Duration::from_millis(200));
    app.end(&at, End::Finished);
    app.act(Act::Find(Some("x".into())));
}

/// An answer never ends the app and never freezes it. The stack is that of the main thread on Linux and macOS, 8 MB;
/// on Windows it is 1 MB.
#[test]
fn broken_markdown_never_ends_the_app() {
    let mut wrong = Vec::new();
    for (n, (name, _)) in dirt().iter().enumerate() {
        let start = Instant::now();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "one_piece_of_dirt"])
            .env("DIRT", n.to_string())
            .env("RUST_MIN_STACK", std::env::var("DIRT_STACK").unwrap_or((8 * 1024 * 1024).to_string()))
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let ended = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break Some(status);
            }
            if start.elapsed() > Duration::from_secs(20) {
                child.kill().unwrap();
                child.wait().unwrap();
                break None;
            }
            std::thread::yield_now();
            std::thread::park_timeout(Duration::from_millis(20));
        };
        match ended {
            Some(status) if status.success() && start.elapsed() < Duration::from_secs(5) => {}
            Some(status) => wrong.push(format!("{name}: {status} after {:.1?}", start.elapsed())),
            None => wrong.push(format!("{name}: frozen for more than 20 s")),
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

fn heavy(name: &str, line: &str, pieces: usize, cx: &mut TestAppContext) -> Duration {
    let mut app = Open::new(cx);
    let at = app.ask("x");
    app.pass(Duration::from_millis(300));
    let (all, mut longest) = (Instant::now(), Duration::ZERO);
    for _ in 0..pieces {
        let start = Instant::now();
        app.hear(Event::Text { conversation: at.0.clone(), answer: at.1.clone(), piece: line.to_owned() });
        longest = longest.max(start.elapsed());
        if all.elapsed() > Duration::from_secs(60) {
            break;
        }
    }
    let chars = app.state(|s| s.conversations[&at.0].answer(&at.1).unwrap().text().len());
    app.end(&at, End::Finished);
    let start = Instant::now();
    app.act(Act::New);
    app.act(Act::Open(at.0.clone()));
    let open = start.elapsed();
    let start = Instant::now();
    app.press("mod-f");
    app.write("zz");
    let find = start.elapsed();
    println!(
        "{name}: {chars} bytes in {:?}, longest frame {longest:?}, opened again in {open:?}, two letters in Find {find:?}",
        all.elapsed()
    );
    longest.max(open)
}

/// The time the processor really worked for this test, so that a busy machine does not count.
fn worked() -> Duration {
    let own = std::fs::read_to_string("/proc/thread-self/schedstat").unwrap_or_default();
    Duration::from_nanos(own.split_whitespace().next().and_then(|n| n.parse().ok()).unwrap_or(0))
}

/// A long but ordinary answer of 120 KB, about 30.000 tokens: a new word is on the screen in under 50 ms (5.).
#[gpui_kit::test]
fn the_end_of_a_long_answer_still_streams(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    let at = app.ask("x");
    app.pass(Duration::from_millis(300));
    let part = "Some **bold** words, `code` and a [link](https://a.example/x) in a paragraph.\n\n- one\n- two\n\n";
    let mut said = Vec::new();
    for kb in [10, 40, 120] {
        while app.state(|s| s.conversations[&at.0].answer(&at.1).unwrap().text().len()) < kb * 1_000 {
            app.hear(Event::Text { conversation: at.0.clone(), answer: at.1.clone(), piece: part.repeat(50) });
        }
        let mut times: Vec<Duration> = (0..40)
            .map(|_| {
                let start = worked();
                app.cx.update(|cx| {
                    let piece = "next words ".to_owned();
                    app.bench.hear(Event::Text { conversation: at.0.clone(), answer: at.1.clone(), piece }, cx);
                });
                app.cx.run_until_parked();
                app.draw(|_, _| {});
                worked().saturating_sub(start)
            })
            .collect();
        times.sort_unstable();
        said.push((kb, times[20]));
    }
    println!("processor time, half of the frames under: {said:?}");
    assert!(said[2].1 < Duration::from_millis(50), "{said:?}");
}

/// Five megabytes in 100 pieces: the window answers within a second at every moment.
#[gpui_kit::test]
fn five_megabytes_of_paragraphs_do_not_freeze_the_window(cx: &mut TestAppContext) {
    let line = "Some **bold** words and a [link](https://a.example/x) in a paragraph.\n\n".repeat(720);
    let worst = heavy("paragraphs", &line, 100, cx);
    assert!(worst < Duration::from_secs(1), "the window stood still for {worst:?}");
}

/// One line without an end.
#[gpui_kit::test]
fn an_endless_line_does_not_freeze_the_window(cx: &mut TestAppContext) {
    let worst = heavy("one line", &"abcdefghij".repeat(1_000), 50, cx);
    assert!(worst < Duration::from_secs(1), "the window stood still for {worst:?}");
}

/// One line of code without an end.
#[gpui_kit::test]
fn an_endless_line_of_code_does_not_freeze_the_window(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    let at = app.ask("x");
    app.pass(Duration::from_millis(300));
    app.hear(Event::Text { conversation: at.0.clone(), answer: at.1.clone(), piece: "```json\n".into() });
    let mut longest = Duration::ZERO;
    for _ in 0..50 {
        let start = Instant::now();
        let piece = "{\"a\":[1,2,3]},".repeat(700);
        app.hear(Event::Text { conversation: at.0.clone(), answer: at.1.clone(), piece });
        longest = longest.max(start.elapsed());
    }
    println!("code line: longest frame {longest:?}");
    assert!(longest < Duration::from_secs(1), "the window stood still for {longest:?}");
}

// --- Sizes ----------------------------------------------------------------------------------------------------------

/// Smaller than the minimum, down to almost nothing: every view and panel is drawn without an end of the app.
#[gpui_kit::test]
fn a_window_smaller_than_the_minimum_does_not_end_the_app(cx: &mut TestAppContext) {
    for (wide, high) in [(480.0, 300.0), (200.0, 120.0), (40.0, 20.0), (1.0, 1.0)] {
        let mut app = Open::sized(wide, high, cx);
        for text in [85, 150] {
            app.cx.update(|cx| app.bench.dress(true, text, cx));
            for view in [View::Chat, View::Home, View::Keys, View::Settings] {
                app.act(Act::Open(ConversationId::new("retry")));
                app.act(Act::Go(view));
                for overlay in [Overlay::Palette, Overlay::Shortcuts, Overlay::NewKey, Overlay::DeleteAll] {
                    app.act(Act::Show(overlay));
                    app.act(Act::Close);
                }
            }
        }
    }
}

/// At the minimum size and 150 % text, with a notice, a reason and a long question, Send is still inside the window.
#[gpui_kit::test]
fn send_stays_in_the_window_at_the_minimum_size(cx: &mut TestAppContext) {
    let mut wrong = Vec::new();
    let mut app = Open::sized(720.0, 520.0, cx);
    for text in TEXT_SIZES {
        app.cx.update(|cx| app.bench.dress(false, text, cx));
        for open in [false, true] {
            app.act(if open { Act::Open(ConversationId::new("retry")) } else { Act::New });
            let place = app.state(|s| s.place());
            for (what, words) in [("short", "hello".to_owned()), ("long", "a line of a question\n".repeat(12))] {
                app.act(Act::Type { place: place.clone(), text: words });
                app.act(Act::Show(Overlay::Palette));
                app.act(Act::Close);
                let bottom = app.draw(|window, _| window.find("send").bounds());
                if bottom.bottom() > px(520.0) || bottom.right() > px(720.0) || bottom.origin.y < px(0.0) {
                    wrong.push(format!("{text} % open={open} {what}: {bottom:?}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The first start fits into the smallest window: the one button can be seen.
#[gpui_kit::test]
fn the_first_start_fits_into_the_smallest_window(cx: &mut TestAppContext) {
    let mut wrong = Vec::new();
    let mut app = Open::with(Demo::first_start(sample::moment()), false, (720.0, 520.0), cx);
    for text in TEXT_SIZES {
        app.cx.update(|cx| app.bench.dress(false, text, cx));
        app.settle();
        for id in ["sign-in", "sign-in-device"] {
            let at = app.draw(|window, _| window.find(id).bounds());
            if at.bottom() > px(520.0) || at.right() > px(720.0) || at.origin.y < px(0.0) {
                wrong.push(format!("{id} at {text} %: {at:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// 5.000 conversations: typing one letter, opening a conversation and one letter in the search stay quick.
#[gpui_kit::test]
fn five_thousand_conversations_stay_quick(cx: &mut TestAppContext) {
    let mut app = Open::with(Demo::crowded(sample::moment(), 5_000), false, (1180.0, 860.0), cx);
    let mut times = Vec::new();
    let mut time = |name: &str, app: &mut Open, keys: &str| {
        let start = Instant::now();
        app.press(keys);
        times.push((name.to_owned(), start.elapsed()));
    };
    time("open the first", &mut app, "mod-1");
    time("next", &mut app, "ctrl-tab");
    time("a letter", &mut app, "a");
    time("a letter", &mut app, "b");
    time("search", &mut app, "mod-k");
    time("a letter in the search", &mut app, "a");
    time("a letter in the search", &mut app, "n");
    time("close", &mut app, "escape");
    time("light or dark", &mut app, "mod-shift-l");
    println!("{times:?}");
    let slow: Vec<_> = times.iter().filter(|t| t.1 > Duration::from_millis(600)).collect();
    assert!(slow.is_empty(), "{slow:?}");
}
