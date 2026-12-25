//! The real windows without a display and without a graphics card: clicks and keys go in, names and states come out.
//! The clock is the test's own, so an answer of several seconds takes milliseconds.

use std::time::Duration;

use blance_desktop::engine::demo::{Demo, sample};
use blance_desktop::engine::{Command, Event};
use blance_desktop::model::{Act, ConversationId, Lang, Overlay, Place, Session, View};
use blance_desktop::ui::testing::{ANSWER, Bench};
use gpui_kit::base::Root;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{App, AppContext as _, Role, TestAppContext, Window, WindowHandle, point, px, size};

const MAIN: &str = if cfg!(target_os = "macos") { "cmd" } else { "ctrl" };

struct Open<'a> {
    cx: &'a mut TestAppContext,
    window: WindowHandle<Root>,
    bench: Bench,
}

impl<'a> Open<'a> {
    fn new(cx: &'a mut TestAppContext) -> Self {
        Self::with(Demo::new(sample::moment()), false, cx)
    }

    fn with(demo: Demo, quick: bool, cx: &'a mut TestAppContext) -> Self {
        let bench = cx.update(|cx| Bench::new(demo, cx));
        cx.run_until_parked();
        let inside = bench.clone();
        let window = cx.open_window(size(px(1180.0), px(860.0)), |window, cx| {
            if quick {
                let view = inside.quick(window, cx);
                Root::new(view, window, cx)
            } else {
                let view = inside.main(window, cx);
                Root::new(view, window, cx)
            }
        });
        // As if a screen reader listened: then the toolkit ends the test when two things have the same name for it.
        gpui_kit::VisualTestContext::from_window(window.into(), cx).simulate_accessibility_activation();
        let mut open = Self { cx, window, bench };
        open.settle();
        open
    }

    fn settle(&mut self) {
        self.cx.run_until_parked();
        self.draw(|_, _| {});
        self.cx.run_until_parked();
    }

    /// Does something in the window and lets everything that follows from it happen.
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

    fn copied(&mut self) -> String {
        self.cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default()
    }
}

#[gpui_kit::test]
fn a_question_is_written_sent_and_answered_with_its_cost(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.press("mod-n");
    app.write("How does an index help?");
    assert_eq!(app.label("most").as_deref(), Some("Counting the cost\u{2026}"));
    app.pass(Duration::from_millis(800));
    assert_eq!(app.label("most").as_deref(), Some("At most Rp 612"), "the cost is there before sending");
    app.press("enter");
    app.pass(Duration::from_millis(1_500));
    assert_eq!(app.label(("running", 1usize)).as_deref(), Some("Writing"));
    assert!(app.has("stop") && !app.has("send"));
    app.pass(ANSWER);
    let cost = app.label(("answer-cost", 1usize)).expect("the answer has its cost");
    assert!(cost.starts_with("Cost Rp "), "{cost}");
    assert!(app.has("send") && !app.has("stop"));
    assert_eq!(app.asks(), 1);
}

#[gpui_kit::test]
fn shift_enter_makes_a_new_line_and_the_other_way_round(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.press("mod-n");
    app.write("one");
    app.press("shift-enter");
    app.write("two");
    assert_eq!(app.asks(), 0);
    let typed = app.state(|s| s.draft(&Place::New).unwrap().text.clone());
    assert_eq!(typed, "one\ntwo");

    let mut settings = app.state(|s| s.settings.clone());
    settings.enter_sends = false;
    app.act(Act::Set(settings));
    app.press("enter");
    assert_eq!(app.asks(), 0, "now Enter is the new line");
    app.press("shift-enter");
    assert_eq!(app.asks(), 1);
}

#[gpui_kit::test]
fn escape_stops_the_answer_and_keeps_what_was_written(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.press("mod-n");
    app.write("sql index");
    app.press("enter");
    app.pass(Duration::from_millis(2_000));
    app.press("escape");
    app.pass(Duration::from_millis(500));
    assert!(app.sent().iter().any(|c| matches!(c, Command::Stop { .. })));
    let (text, running) = app.state(|s| {
        let c = s.current().unwrap();
        (c.last_answer().unwrap().text().len(), c.is_running())
    });
    assert!(text > 100 && !running);
    assert!(app.label(("answer-cost", 1usize)).is_some(), "a stopped answer costs what was written");
}

#[gpui_kit::test]
fn the_list_opens_conversations_with_the_mouse_and_the_keyboard(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.click(("conversation", 2usize));
    assert_eq!(app.label("title").as_deref(), Some("SQL: monthly cohort table"));
    app.press("mod-1");
    assert_eq!(app.label("title").as_deref(), Some("Retry policy for webhooks"));
    app.press("ctrl-tab");
    assert_eq!(app.label("title").as_deref(), Some("Terjemahan kontrak sewa"));
    app.press("ctrl-shift-tab");
    app.press("ctrl-shift-tab");
    assert_eq!(app.label("title").as_deref(), Some("Names for the billing service"));
}

/// One drag over a paragraph, a table and code, and one shortcut copies all of it.
#[gpui_kit::test]
fn a_whole_answer_can_be_selected_and_copied(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.click(("conversation", 2usize));
    app.act(Act::Find(Some("exponential".into())));
    app.act(Act::Find(None));
    app.pass(Duration::from_millis(200));
    app.draw(|window, cx| {
        let answer = window.find(("answer", 1usize)).bounds();
        let list = window.find("title").bounds();
        let top = answer.origin.y.max(list.bottom() + px(40.0));
        let from = point(answer.origin.x + px(1.0), top);
        window.drag(from, point(answer.right() - px(60.0), px(640.0)), cx);
    });
    app.press("mod-c");
    let copied = app.copied();
    for part in ["Schedule", "64 s", "fn delay(attempt"] {
        assert!(copied.contains(part), "missing {part} in {copied:?}");
    }
}

#[gpui_kit::test]
fn copy_retry_edit_and_the_way_back_to_the_first_answer(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.click(("conversation", 1usize));
    app.click(("copy", 1usize));
    assert!(app.copied().starts_with("**Article 4. Payment**"));
    app.click(("retry", 1usize));
    app.pass(ANSWER);
    let place = |app: &mut Open| {
        app.state(|s| {
            let c = s.current().unwrap();
            c.place(c.last_answer().unwrap())
        })
    };
    assert_eq!(place(&mut app), (2, 2));
    app.click(("before", 1usize));
    assert_eq!(place(&mut app), (1, 2));
    // Up in the empty field takes the question back.
    app.press("up");
    assert!(app.has("cancel-edit"));
    app.write(" Kurz bitte.");
    app.press("enter");
    app.pass(ANSWER);
    let (questions, text) = app.state(|s| {
        let c = s.current().unwrap();
        (c.place(c.last_question().unwrap()), c.last_question().unwrap().text().to_owned())
    });
    assert_eq!(questions, (2, 2));
    assert!(text.ends_with("biasa. Kurz bitte."), "{text}");
}

#[gpui_kit::test]
fn the_hard_moments_say_what_happened_and_offer_the_way_out(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    let ask = |app: &mut Open, text: &str| {
        app.press("mod-n");
        app.write(text);
        app.press("enter");
        app.pass(Duration::from_millis(600));
    };
    ask(&mut app, "demo balance");
    assert_eq!(
        app.label(("trouble", 1usize)).as_deref(),
        Some("Your balance is Rp 1.200. This answer could cost up to Rp 1.900, so it was not started.")
    );
    assert_eq!(app.label(("repair", 10usize)).as_deref(), Some("Add credit"));
    app.click(("repair", 11usize));
    app.pass(ANSWER);
    assert!(app.label(("answer-cost", 1usize)).is_some(), "the shorter answer fits");

    ask(&mut app, "demo broken webhook");
    app.pass(Duration::from_millis(3_000));
    assert_eq!(
        app.label(("trouble", 1usize)).as_deref(),
        Some("The connection broke. The part above is saved. It cost Rp 212.")
    );

    ask(&mut app, "demo cap");
    assert_eq!(app.label(("trouble", 1usize)).as_deref(), Some("This key has reached its cap of Rp 50.000."));
    assert!(app.label("cap").unwrap().ends_with("Stopped at its cap"));
    app.click(("repair", 10usize));
    assert_eq!(app.state(|s| s.view), View::Keys);
    assert!(app.has("save-cap"), "the row of this key is open");
}

#[gpui_kit::test]
fn offline_the_question_waits_in_the_field(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.press("mod-n");
    app.hear(Event::Online(false));
    assert_eq!(
        app.label("blocked").as_deref(),
        Some("You are offline. You can read and search; sending waits until you are back.")
    );
    app.write("wait for me");
    app.press("enter");
    app.hear(Event::Online(true));
    app.pass(Duration::from_secs(2));
    assert_eq!(app.asks(), 0, "nothing is sent by itself");
    assert!(!app.has("blocked"));
    app.click("send");
    assert_eq!(app.asks(), 1);
}

#[gpui_kit::test]
fn signed_out_elsewhere_everything_can_still_be_read(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.click(("conversation", 1usize));
    app.hear(Event::Session(Session::Ended));
    assert_eq!(
        app.label("blocked").as_deref(),
        Some("This computer was signed out. Your conversations are still here.")
    );
    assert!(app.has(("answer", 1usize)) && !app.has("balance"));
    app.click("unblock");
    app.pass(Duration::from_secs(4));
    assert!(app.has("balance") && !app.has("blocked"));
}

#[gpui_kit::test]
fn search_is_operated_with_a_few_letters_and_the_arrow_keys(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.press("mod-k");
    assert!(app.has("panel"));
    app.write("idempotent");
    app.pass(Duration::from_millis(200));
    assert_eq!(app.label(("item", 0usize)).as_deref(), Some("Retry policy for webhooks"));
    app.press("down");
    app.press("enter");
    assert!(!app.has("panel"));
    assert_eq!(app.label("title").as_deref(), Some("SQL: monthly cohort table"));
    // The panel opens empty again, and Escape closes it.
    app.press("mod-k");
    app.write("dark");
    app.press("enter");
    assert_eq!(app.state(|s| s.settings.looks), blance_desktop::model::Looks::Dark);
    app.press("mod-k");
    app.press("escape");
    assert!(!app.has("panel"));
}

#[gpui_kit::test]
fn the_model_is_chosen_with_its_price_beside_it(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.click(("conversation", 1usize));
    app.press("mod-shift-m");
    app.write("haiku");
    app.press("enter");
    assert_eq!(app.label("model").as_deref(), Some("Model Claude Haiku 5.5"));
    let kept = app.sent().into_iter().any(|c| matches!(c, Command::Keep(m) if m.model == "claude-haiku-5-5"));
    assert!(kept);
}

#[gpui_kit::test]
fn find_counts_the_hits_and_walks_through_them(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.press("mod-1");
    app.press("mod-f");
    app.write("event");
    let first = app.label("hits").unwrap();
    assert!(first.starts_with("1 of "), "{first}");
    app.press("enter");
    assert!(app.label("hits").unwrap().starts_with("2 of "));
    app.press("escape");
    assert!(!app.has("hits"));
}

#[gpui_kit::test]
fn a_key_gets_a_new_cap_a_pause_and_a_brother(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.click("go-Keys");
    assert_eq!(app.label("page-title").as_deref(), Some("6 keys. 1 stopped, 1 near its cap."));
    // The stopped key is first.
    assert!(app.label(("key", 0usize)).unwrap().starts_with("batch-import, Stopped at its cap"));
    app.click(("open-key", 0usize));
    app.draw(|window, cx| window.click("save-cap", cx));
    app.pass(Duration::from_millis(400));
    app.click(("open-key", 1usize));
    app.click("allowed");
    app.pass(Duration::from_millis(400));
    let sent = app.sent();
    assert!(sent.iter().any(|c| matches!(c, Command::SetCap { .. })));
    assert!(sent.iter().any(|c| matches!(c, Command::Pause { paused: true, .. })));

    app.click("new-key");
    app.press("enter");
    assert!(app.has("panel"), "a key needs a name");
    app.write("my-app");
    app.press("enter");
    app.pass(Duration::from_millis(400));
    assert_eq!(app.label("page-title").as_deref().map(|t| &t[..7]), Some("7 keys."));
    let made = app.sent().into_iter().find_map(|c| match c {
        Command::MakeKey { name, cap, .. } => Some((name, cap.whole_rupiah())),
        _ => None,
    });
    assert_eq!(made, Some(("my-app".to_owned(), 50_000)));
}

#[gpui_kit::test]
fn home_says_the_balance_in_words_and_as_a_table(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.click("balance");
    let hero = app.label("hero").unwrap();
    assert_eq!(
        hero,
        "Rp 202.268 left. At this week\u{2019}s pace it lasts to Wednesday 30 December. \
         Rp 199.388 is free. Rp 2.880 is held by 3 running requests."
    );
    app.click("as-table");
    assert!(app.has("floor-table"));
}

#[gpui_kit::test]
fn a_deleted_conversation_comes_back_with_undo(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    let id = app.state(|s| s.listed()[1].id.clone());
    app.act(Act::Delete(id.clone()));
    let number = app.state(|s| s.notices.last().map(|n| n.0)).unwrap();
    app.click(("notice-act", usize::try_from(number).unwrap()));
    app.pass(Duration::from_secs(11));
    assert!(app.state(|s| s.conversations.contains_key(&id)));
    app.act(Act::Delete(id.clone()));
    app.pass(Duration::from_secs(11));
    assert!(app.sent().contains(&Command::Delete(id)));
}

#[gpui_kit::test]
fn the_first_start_has_one_button(cx: &mut TestAppContext) {
    let mut app = Open::with(Demo::first_start(sample::moment()), false, cx);
    assert!(app.has("sign-in") && !app.has("composer"));
    app.click("sign-in-device");
    assert_eq!(app.label("code").as_deref(), Some("KQ7M-2XWP"));
    app.click("cancel");
    app.click("sign-in");
    assert!(app.has("waiting"));
    app.pass(Duration::from_secs(4));
    assert!(app.has("composer"), "after the sign-in the field is there");
}

#[gpui_kit::test]
fn the_quick_window_asks_and_answers_in_place(cx: &mut TestAppContext) {
    let mut app = Open::with(Demo::new(sample::moment()), true, cx);
    app.write("Should the cap be on the key?");
    app.press("enter");
    app.pass(ANSWER);
    assert!(app.label(("answer-cost", 0usize)).is_some());
    assert!(app.has("open-in-app"));
    let (open, quick) = app.state(|s| (s.open.clone(), s.quick.conversation.clone()));
    assert!(open.is_none() && quick.is_some(), "the main window stays where it was");
}

#[gpui_kit::test]
fn f6_walks_between_list_conversation_and_field(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.press("mod-1");
    app.press("f6");
    app.press("tab");
    app.press("tab");
    app.press("enter");
    let title = app.label("title").unwrap();
    assert_ne!(title, "Retry policy for webhooks", "Tab goes on inside the list and Enter opens a conversation");
}

#[gpui_kit::test]
fn tab_never_leaves_an_open_panel(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.act(Act::Go(View::Keys));
    app.act(Act::Show(Overlay::NewKey));
    // Two fields, four periods, Cancel and the button: the eighth step is the first field again.
    for _ in 0..8 {
        app.press("tab");
    }
    app.write("round-trip");
    app.press("enter");
    let made = app.sent().into_iter().any(|c| matches!(c, Command::MakeKey { name, .. } if name == "round-trip"));
    assert!(made);
}

#[gpui_kit::test]
fn everything_that_can_be_pressed_has_a_name(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    let retry = ConversationId::new("retry");
    let views: [Vec<Act>; 6] = [
        vec![Act::Open(retry)],
        vec![Act::Go(View::Home)],
        vec![Act::Go(View::Keys), Act::OpenKey(Some(sample::own_key()))],
        vec![Act::Go(View::Settings)],
        vec![Act::Go(View::Chat), Act::Show(Overlay::Palette)],
        vec![Act::Close, Act::Show(Overlay::NewKey)],
    ];
    for acts in views {
        acts.iter().cloned().for_each(|act| app.act(act));
        app.draw(|window, _| {
            for role in [Role::Button, Role::Switch, Role::ListItem, Role::RadioButton, Role::ListBoxOption] {
                for element in window.find_all_by_role(role) {
                    assert!(element.label().is_some_and(|l| !l.trim().is_empty()), "{acts:?}: {role:?} without a name");
                }
            }
        });
    }
}

#[gpui_kit::test]
fn the_whole_app_speaks_indonesian(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    let mut settings = app.state(|s| s.settings.clone());
    settings.language = Lang::Id;
    app.act(Act::Set(settings));
    app.click("go-Kunci");
    assert_eq!(app.label("page-title").as_deref(), Some("6 kunci. 1 berhenti, 1 mendekati batas."));
}

/// The text of a model can ask for pictures and offer links to anything. Neither may do something by itself.
#[gpui_kit::test]
fn nothing_in_an_answer_reaches_outside(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.press("mod-n");
    app.write("x");
    app.press("enter");
    app.pass(Duration::from_millis(300));
    let (conversation, answer) = app.state(|s| {
        let c = s.current().unwrap();
        (c.id.clone(), c.last_answer().unwrap().id.clone())
    });
    let piece =
        "![a](https://evil.example/p.png?q=secret)\n\n[file](file:///etc/passwd) and <img src=x>\n\n".to_owned();
    app.hear(Event::Text { conversation, answer, piece });
    app.pass(Duration::from_millis(300));
    assert!(app.has("picture-https://evil.example/p.png?q=secret"));
    app.act(Act::OpenLink("file:///etc/passwd".into()));
    assert_eq!(app.cx.opened_url(), None);
}

/// The engine can fall over in the middle of an answer. Then nothing says "Writing" for ever, what was written stays, and
/// one press starts another engine.
#[gpui_kit::test]
fn an_engine_that_falls_over_ends_its_answers_and_can_be_started_again(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.press("mod-n");
    app.write("sql index");
    app.press("enter");
    app.pass(Duration::from_millis(2_000));
    app.bench.end_engine();
    app.pass(Duration::from_millis(100));
    let (running, text) = app.state(|s| (s.running(), s.current().unwrap().last_answer().unwrap().text().len()));
    assert!(running == 0 && text > 100, "{running} running, {text} bytes kept");
    assert!(app.label("blocked").unwrap().starts_with("Something in the app has stopped."));
    app.write("again");
    app.press("enter");
    assert_eq!(app.asks(), 1, "only the first question went out");
    app.click("unblock");
    app.pass(Duration::from_millis(200));
    assert_eq!(app.label("blocked"), None);
    app.click("send");
    app.pass(ANSWER);
    assert_eq!(app.state(|s| s.running()), 0);
    assert!(app.label(("answer-cost", 3usize)).is_some(), "the new engine answers");
}

/// What was typed a moment before the end is kept, and the engine is told to finish.
#[gpui_kit::test]
fn the_last_words_are_kept_when_the_app_ends(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.press("mod-n");
    app.write("not sent yet");
    app.cx.update(|cx| app.bench.leave(cx));
    app.settle();
    let sent = app.sent();
    let draft = sent.iter().position(|c| matches!(c, Command::KeepDraft { draft, .. } if draft.text == "not sent yet"));
    let quit = sent.iter().position(|c| *c == Command::Quit);
    assert!(draft.is_some() && draft < quit, "{sent:?}");
    assert!(app.cx.update(|cx| app.bench.is_over(cx)), "the engine has closed its side");
    assert!(!app.has("blocked"), "an end that was asked for is no accident");
}

/// What was held and not used goes back before the eyes of the customer, and then the receipt is as always.
#[gpui_kit::test]
fn an_answer_settles_in_steps_and_says_what_came_back(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.press("mod-n");
    app.write("Should the cap be on the key?");
    app.press("enter");
    while app.state(|s| s.running()) > 0 {
        app.pass(Duration::from_millis(50));
    }
    assert!(!app.has(("numbers", 1usize)), "the money is still moving");
    assert!(app.label(("answer-cost", 1usize)).unwrap().starts_with("Cost Rp "));
    app.pass(Duration::from_secs(4));
    assert!(app.has(("numbers", 1usize)), "tokens and seconds, as in every receipt");
}

/// Selecting goes over the parts that an answer is made of.
#[gpui_kit::test]
fn a_long_answer_is_drawn_in_parts_and_copied_as_one(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.press("mod-n");
    app.write("x");
    app.press("enter");
    app.pass(Duration::from_millis(300));
    let (conversation, answer) = app.state(|s| {
        let c = s.current().unwrap();
        (c.id.clone(), c.last_answer().unwrap().id.clone())
    });
    let piece = "Before.\n\n```rust\nfn a() {}\n```\n\nAfter **it**.\n\n| a | b |\n|---|---|\n| 1 | 2 |\n".to_owned();
    app.hear(Event::Text { conversation, answer, piece });
    app.pass(Duration::from_millis(200));
    let (from, to) = app.draw(|window, _| {
        let first = window.find(("answer", 1usize)).bounds();
        let end = window.find(("running", 1usize)).bounds();
        (
            point(first.origin.x + px(1.0), first.origin.y + px(6.0)),
            point(first.right() - px(90.0), end.origin.y - px(24.0)),
        )
    });
    app.draw(|window, cx| window.drag(from, to, cx));
    app.press("mod-c");
    let copied = app.copied();
    for part in ["Before.", "fn a() {}", "After it.", "a", "2"] {
        assert!(copied.contains(part), "missing {part} in {copied:?}");
    }
}

/// Without a preset there is something to begin with, and it is only written, never sent.
#[gpui_kit::test]
fn a_first_conversation_offers_beginnings_that_only_fill_the_field(cx: &mut TestAppContext) {
    let mut app = Open::with(Demo::first_start(sample::moment()), false, cx);
    app.click("sign-in");
    app.pass(Duration::from_secs(4));
    assert!(app.label("model").unwrap().starts_with("Model Claude"), "the models are there with the sign-in");
    app.click(("idea", 1usize));
    let typed = app.state(|s| s.draft(&Place::New).unwrap().text.clone());
    assert!(typed.starts_with("Translate this"));
    assert_eq!(app.asks(), 0);
}

/// The app knows that the credit is not enough and says it before the server has to.
#[gpui_kit::test]
fn a_question_that_needs_more_than_there_is_says_so_before(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    let mut balance = app.state(|s| s.account.balance.unwrap());
    balance.free_idr_micro = blance_money::Micros::ZERO;
    app.hear(Event::Balance(balance));
    app.press("mod-n");
    app.write("How does an index help?");
    app.pass(Duration::from_millis(800));
    assert_eq!(app.label("most").as_deref(), Some("Needs up to Rp 612, you have Rp 0"));
    assert!(app.has("short-of") && app.has("send"), "the server decides, so Send stays");
}

#[gpui_kit::test]
fn a_new_account_sees_what_credit_becomes(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    // Going there asks the server, and here the server is the test.
    app.act(Act::Go(View::Home));
    let mut floor = sample::floor();
    floor.days.clear();
    floor.before_idr_micro = blance_money::Micros::ZERO;
    floor.held_idr_micro = blance_money::Micros::ZERO;
    floor.free_idr_micro = blance_money::Micros::ZERO;
    app.hear(Event::Floor(Box::new(floor)));
    app.hear(Event::Balance(blance_shapes::Balance::default()));
    app.hear(Event::Requests(Vec::new()));
    assert_eq!(app.label("hero").as_deref(), Some("Rp 0. Nothing is laid yet. The credit you add becomes tiles."));
    assert_eq!(app.label(("amount", 1usize)).as_deref(), Some("Add Rp 100.000"));
    assert!(app.has("first-question"));
}

/// What a screen reader finds in the window: the role and the words of everything that has a role.
fn heard(app: &mut Open<'_>) -> Vec<(String, String)> {
    app.settle();
    // A frame as it comes by itself, when only the cursor blinks. What did not change is drawn from memory then.
    let window = app.window.into();
    for _ in 0..3 {
        app.cx.executor().advance_clock(Duration::from_millis(600));
        app.cx.run_until_parked();
    }
    let tree = app.cx.update_window(window, |_, window, _| window.debug_a11y_tree_json());
    let tree = tree.unwrap().expect("somebody listens");
    let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
    let word = |aria: &serde_json::Value, name: &str| aria[name].as_str().unwrap_or_default().to_owned();
    let nodes = tree["nodes"].as_object().unwrap().values().map(|node| &node["aria"]);
    nodes.map(|aria| (word(aria, "role"), word(aria, "label") + &word(aria, "value"))).collect()
}

/// Words that are only drawn are not heard. A sentence that matters has a role and says itself.
#[gpui_kit::test]
fn a_screen_reader_hears_every_step_of_the_sign_in_and_the_whole_conversation(cx: &mut TestAppContext) {
    #[track_caller]
    fn has(app: &mut Open<'_>, words: &str) {
        let all = heard(app);
        for (role, said) in &all {
            let must_speak = matches!(role.as_str(), "Alert" | "Button" | "Heading" | "Article" | "Label" | "ListItem");
            assert!(!must_speak || !said.is_empty(), "a silent {role}: {all:?}");
        }
        assert!(all.iter().any(|(_, said)| said.contains(words)), "nobody hears {words:?}: {all:?}");
    }
    let mut app = Open::with(Demo::first_start(sample::moment()), false, cx);
    has(&mut app, "Every answer shows what it costs.");
    app.click("sign-in-device");
    has(&mut app, "on any device and type this code:");
    has(&mut app, "KQ7M-2XWP");
    app.click("cancel");
    app.hear(blance_desktop::engine::Event::SigningIn(Some(blance_desktop::model::SignIn::Failed(
        "It took long.".into(),
    ))));
    has(&mut app, "It took long.");
    app.click("sign-in");
    has(&mut app, "Your browser is open.");
    app.pass(Duration::from_secs(4));
    app.write("Should the cap be on the key?");
    app.press("enter");
    has(&mut app, "Your question: Should the cap be on the key?");
    app.pass(ANSWER);
    has(&mut app, "Answer finished, Rp ");
    has(&mut app, "Copy this answer");
    for part in ["New conversation", "Conversations", "Balance Rp ", "Message", "Send"] {
        has(&mut app, part);
    }
}

/// Only somebody who looks elsewhere is told by the system, and the notice leads to what it is about.
#[gpui_kit::test]
fn a_notice_of_the_system_comes_when_nobody_looks_and_leads_to_the_conversation(cx: &mut TestAppContext) {
    let mut app = Open::new(cx);
    app.cx.update(|cx| cx.set_app_identity("com.blanceai.desktop", "BlanceAI"));
    let bench = app.bench.clone();
    app.cx.update(|cx| bench.answer_notices(cx));
    app.act(Act::New);
    app.write("demo broken");
    app.press("enter");
    app.pass(ANSWER);
    assert!(app.cx.shown_system_notifications().is_empty(), "the customer sees the window");
    app.act(Act::New);
    app.write("demo broken, once more");
    app.press("enter");
    let id = app.state(|s| s.open.clone()).unwrap();
    app.act(Act::Seen(false));
    app.act(Act::New);
    app.pass(ANSWER);
    let shown = app.cx.shown_system_notifications();
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!((shown[0].tag.as_ref(), shown[0].title.as_ref()), (id.as_str(), "demo broken, once more"));
    let pressed = gpui_kit::SystemNotificationResponse { tag: shown[0].tag.clone(), action_id: None };
    app.cx.simulate_system_notification_response(pressed);
    app.settle();
    assert_eq!(app.state(|s| s.open.clone()), Some(id));
}
