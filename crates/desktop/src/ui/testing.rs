//! The one door for tests and pictures: it opens the real windows with the demo behind them, on a clock that the test
//! moves. The rest of the tests knows the toolkit only through this file.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use blance_common::TestClock;
use gpui_kit::{App, AppContext as _, Entity, Task, Window};

use super::quick::QuickWindow;
use super::store::{Engines, Hub, Store};
use super::window::MainWindow;
use crate::engine::demo::{Demo, drive, sample};
use crate::engine::{Command, Door, Inside, door, real};
use crate::model::{Act, Looks, Mint, Settings, State};
use crate::shell::Nothing;

/// The app with a demo engine that runs on the clock of the test.
#[derive(Clone)]
pub struct Bench {
    hub: Hub,
    /// Every command the window sent, in order.
    pub sent: async_channel::Receiver<Command>,
    engine: Rc<RefCell<Option<Task<()>>>>,
}

impl Bench {
    /// Connects the app with `demo`. Nothing is drawn before a window is opened.
    pub fn new(demo: Demo, cx: &mut App) -> Self {
        super::prepare(cx);
        let clock = TestClock::new(sample::moment());
        let hands = clock.clone();
        let (log, sent) = async_channel::unbounded();
        let engine = Rc::new(RefCell::new(None));
        let (running, first) = (engine.clone(), RefCell::new(Some(demo)));
        let engines: Engines = Rc::new(move |cx| {
            let demo = first.take().unwrap_or_else(|| Demo::new(sample::moment()));
            let (door, task) = start(demo, log.clone(), hands.clone(), cx);
            running.replace(Some(task));
            Some(door)
        });
        let hub = Hub::new(engines, std::sync::Arc::new(clock), Mint::new("test"), Box::new(Nothing), cx);
        Self { hub, sent, engine }
    }

    /// Connects the app with the real engine, which runs on a thread of its own in real time. `make` gives it a place and
    /// a server, each time that it is started. The timers of the window stay on the clock of the test. `sent` stays empty.
    pub fn real(make: impl Fn() -> real::Setup + 'static, cx: &mut App) -> Self {
        super::prepare(cx);
        let clock = make().clock;
        let engines: Engines = Rc::new(move |_| {
            let (outer, inside) = door();
            real::spawn(make(), inside).ok().map(|_| outer)
        });
        let mint = Mint::new(blance_common::random_base62(12));
        let hub = Hub::new(engines, clock, mint, Box::new(Nothing), cx);
        Self { hub, sent: async_channel::bounded(1).1, engine: Rc::default() }
    }

    /// The engine falls over, in the middle of whatever it does.
    pub fn end_engine(&self) {
        self.engine.replace(None);
    }

    /// Everything that happens before the app ends.
    pub fn leave(&self, cx: &mut App) {
        self.hub.0.update(cx, |store, cx| store.leave(cx));
    }

    /// The engine has closed its side.
    pub fn is_over(&self, cx: &App) -> bool {
        self.hub.0.read(cx).over
    }

    /// The content of the main window.
    pub fn main(&self, window: &mut Window, cx: &mut App) -> Entity<MainWindow> {
        let hub = self.hub.clone();
        cx.new(|cx| MainWindow::new(hub, window, cx))
    }

    /// The content of the quick window.
    pub fn quick(&self, window: &mut Window, cx: &mut App) -> Entity<QuickWindow> {
        let hub = self.hub.clone();
        cx.new(|cx| QuickWindow::new(hub, window, cx))
    }

    /// The state behind the windows.
    pub fn state<'a>(&self, cx: &'a App) -> &'a State {
        self.hub.state(cx)
    }

    /// Does something without a click, to prepare a test.
    pub fn act(&self, act: Act, cx: &mut App) {
        self.hub.act(act, cx);
    }

    /// Says something in the name of the engine.
    pub fn hear(&self, event: crate::engine::Event, cx: &mut App) {
        self.hub.0.update(cx, |store, cx| store.hear(event, cx));
    }

    /// Sets theme and text size.
    pub fn dress(&self, dark: bool, text_size: u16, cx: &mut App) {
        let looks = if dark { Looks::Dark } else { Looks::Light };
        let settings = Settings { looks, text_size, ..self.state(cx).settings.clone() };
        self.act(Act::Set(settings), cx);
    }

    /// Notices of the system are answered as in the finished app.
    pub fn answer_notices(&self, cx: &App) {
        super::answer_notices(&self.hub, cx);
    }

    /// The store, to wait for it.
    pub fn store(&self) -> &Entity<Store> {
        &self.hub.0
    }
}

/// Starts a demo on the clock of the test and writes down every command it gets.
fn start(demo: Demo, log: async_channel::Sender<Command>, hands: TestClock, cx: &App) -> (Door, Task<()>) {
    let (outer, inside) = door();
    // Between window and demo, so that a test can read what was sent.
    let (commands, passed) = async_channel::bounded(256);
    let (from, to) = (inside.commands, inside.events);
    let executor = cx.background_executor().clone();
    let start = executor.now();
    let (times, sleeps) = (executor.clone(), executor.clone());
    let task = executor.spawn(async move {
        let pass = async move {
            while let Ok(command) = from.recv().await {
                log.send(command.clone()).await.ok();
                if commands.send(command).await.is_err() {
                    return;
                }
            }
        };
        let demo = drive(
            demo,
            Inside { commands: passed, events: to },
            move || {
                let gone = times.now().duration_since(start);
                hands.set(sample::moment().plus(gone));
                gone
            },
            move |wait| sleeps.timer(wait),
        );
        futures_util::future::join(pass, demo).await;
    });
    (outer, task)
}

/// The time a whole answer of the demo needs at most.
pub const ANSWER: Duration = Duration::from_secs(8);
