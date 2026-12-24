//! The main window of the app in front of the real engine.

use std::time::{Duration, Instant};

use blance_desktop::engine::real::Setup;
use blance_desktop::model::{Act, Answer, ConversationId, End, Place, Session, State};
use blance_desktop::ui::testing::Bench;
use blance_e2e::Person;
use gpui_kit::base::Root;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{App as Cx, AppContext as _, ElementId, TestAppContext, Window, WindowHandle, px, size};

use super::{LONG, World};

/// The app, and what a person does with it.
pub struct App<'a> {
    pub cx: &'a mut TestAppContext,
    window: WindowHandle<Root>,
    pub bench: Bench,
    /// How long something may take before the test ends.
    pub patience: Duration,
}

impl<'a> App<'a> {
    /// Starts the app on the computer of this world.
    pub fn start(world: &World, cx: &'a mut TestAppContext) -> Self {
        Self::start_with(world.setup(), cx)
    }

    pub fn start_with(setup: impl Fn() -> Setup + 'static, cx: &'a mut TestAppContext) -> Self {
        // The engine works in real time on threads of its own.
        cx.executor().allow_parking();
        let bench = cx.update(|cx| Bench::real(setup, cx));
        let inside = bench.clone();
        let window = cx.open_window(size(px(1180.0), px(860.0)), |window, cx| {
            let view = inside.main(window, cx);
            Root::new(view, window, cx)
        });
        // As if a screen reader listened: then the toolkit ends the test when two things have the same name for it.
        gpui_kit::VisualTestContext::from_window(window.into(), cx).simulate_accessibility_activation();
        let mut app = Self { cx, window, bench, patience: LONG };
        app.until("the disk was read", |s| s.ready);
        app
    }

    /// The same, signed in with a cap of its own.
    pub fn signed_in(world: &World, person: &Person, cap: u32, cx: &'a mut TestAppContext) -> Self {
        let mut app = Self::start(world, cx);
        app.sign_in(world, person, cap);
        app
    }

    pub fn sign_in(&mut self, world: &World, person: &Person, cap: u32) {
        self.until("nobody is signed in", |s| s.account.session == Session::SignedOut);
        // With conversations on the disk the app is open, and the field asks for the sign-in.
        let button = if self.has("sign-in") { "sign-in" } else { "unblock" };
        self.click(button);
        self.eventually("the browser opens", |_| world.has_tab());
        world.allow(person, cap);
        self.until("the account is there", |s| {
            let a = &s.account;
            a.signed_in()
                && a.balance.is_some()
                && a.floor.is_some()
                && !a.models.is_empty()
                && a.own_key.is_some_and(|key| a.key(key).is_some())
        });
    }

    /// Waits until the state is so. It ends the test with the words when that takes too long.
    #[track_caller]
    pub fn until(&mut self, what: &str, is: impl Fn(&State) -> bool) {
        self.eventually(what, |app| app.state(&is));
    }

    #[track_caller]
    pub fn eventually(&mut self, what: &str, mut is: impl FnMut(&mut Self) -> bool) {
        let end = Instant::now() + self.patience;
        loop {
            self.settle();
            if is(self) {
                return;
            }
            if Instant::now() > end {
                let state = self.state(|s| {
                    let answers: Vec<_> = s
                        .conversations
                        .values()
                        .flat_map(|c| c.messages().iter().filter_map(|m| m.answer()))
                        .map(|a| (a.phase.clone(), a.receipt.clone(), a.text().to_owned()))
                        .collect();
                    format!("{:?} online {} {answers:?} {:?}", s.account.session, s.online, s.notices)
                });
                panic!("this did not happen: {what}\n{state}");
            }
            std::thread::sleep(Duration::from_millis(3));
        }
    }

    pub fn settle(&mut self) {
        self.cx.run_until_parked();
        self.draw(|_, _| {});
    }

    /// Does something in the window and lets everything that follows from it happen.
    pub fn draw<R>(&mut self, act: impl FnOnce(&mut Window, &mut Cx) -> R) -> R {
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

    pub fn click(&mut self, id: impl Into<ElementId>) {
        let id = id.into();
        self.draw(|window, cx| window.click(id, cx));
    }

    pub fn press(&mut self, keys: &str) {
        let keys = keys.replace("mod", if cfg!(target_os = "macos") { "cmd" } else { "ctrl" });
        self.draw(|window, cx| window.press(&keys, cx));
    }

    pub fn write(&mut self, text: &str) {
        self.draw(|window, cx| window.input(text, cx));
    }

    /// Lets the timers of the window run on: counting, keeping a draft, the time for Undo.
    pub fn pass(&mut self, time: Duration) {
        for _ in 0..time.as_millis() / 50 {
            self.cx.executor().advance_clock(Duration::from_millis(50));
            self.cx.run_until_parked();
        }
        self.settle();
    }

    pub fn label(&mut self, id: impl Into<ElementId>) -> Option<String> {
        let id = id.into();
        self.draw(|window, _| window.try_find(id).and_then(|e| e.label().map(str::to_owned)))
    }

    pub fn has(&mut self, id: impl Into<ElementId>) -> bool {
        let id = id.into();
        self.draw(|window, _| window.try_find(id).is_some())
    }

    pub fn act(&mut self, act: Act) {
        self.cx.update(|cx| self.bench.act(act, cx));
        self.settle();
    }

    pub fn state<R>(&mut self, read: impl FnOnce(&State) -> R) -> R {
        self.cx.update(|cx| read(self.bench.state(cx)))
    }

    /// Types a question into the field and sends it. Gives its conversation.
    pub fn ask(&mut self, question: &str) -> ConversationId {
        self.write(question);
        self.press("enter");
        self.state(|s| s.open.clone()).expect("the question was sent")
    }

    /// The same in a new conversation.
    pub fn ask_new(&mut self, question: &str) -> ConversationId {
        self.press("mod-n");
        self.ask(question)
    }

    /// The last answer of a conversation.
    pub fn answer(&mut self, id: &ConversationId) -> Answer {
        self.state(|s| s.conversations[id].last_answer().and_then(|m| m.answer()).cloned()).expect("an answer")
    }

    /// Waits until the last answer has ended, and gives it.
    #[track_caller]
    pub fn answered(&mut self, id: &ConversationId) -> Answer {
        self.eventually("the answer ends", |app| app.answer(id).end().is_some());
        self.answer(id)
    }

    /// Waits until the last answer has ended so, with its cost.
    #[track_caller]
    pub fn paid(&mut self, id: &ConversationId, end: &End) -> Answer {
        let answer = self.answered(id);
        assert_eq!(answer.end(), Some(end), "{answer:?}");
        self.eventually("the cost is known", |app| app.answer(id).cost().is_some());
        self.answer(id)
    }

    pub fn draft(&mut self, place: &Place) -> String {
        self.state(|s| s.draft(place).map(|d| d.text.clone())).unwrap_or_default()
    }

    /// Ends the app as Ctrl Q does, and waits until the engine has written everything.
    pub fn quit(&mut self) {
        let bench = self.bench.clone();
        self.cx.update(|cx| bench.leave(cx));
        self.eventually("the engine has finished", |app| app.cx.update(|cx| app.bench.is_over(cx)));
    }
}
