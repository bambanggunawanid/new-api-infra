use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use blance_common::SharedClock;
use blance_money::{Micros, text::rupiah};
use gpui_kit::{
    App, AppContext as _, Bounds, ClipboardItem, Context, Entity, EventEmitter, Pixels, Point, SharedString,
    SystemNotification, Task, WindowAppearance,
};

use super::look::Look;
use crate::engine::{Command, Door, Event};
use crate::model::{Act, ConversationId, Effect, Input, Looks, MessageId, Mint, Place, State, Timer, View};
use crate::shell::{Shell, TrayFacts};

/// Held money blinks in two steps of this length, as on the website.
const BLINK: Duration = Duration::from_millis(600);
/// Events that are taken at once before the window draws again.
const AT_ONCE: usize = 64;

/// What a view must do that the state alone cannot.
#[derive(Clone, Debug, PartialEq)]
pub enum Signal {
    /// An answer grew. Everything else is as it was, so only the answer needs to be drawn.
    Grew {
        conversation: ConversationId,
        answer: MessageId,
    },
    Fill(Place),
    Focus(Place),
    /// The cursor into the field of Find.
    FocusFind,
    Reveal,
    Raise,
}

/// Starts an engine and gives the window's side of its door. Called again when the customer starts it again after it has
/// ended; `None` when it cannot be started.
pub type Engines = Rc<dyn Fn(&mut App) -> Option<Door>>;

/// An answer that is being settled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settling {
    pub held: Micros,
    pub cost: Micros,
    /// Pairs of columns that have been lifted from the right.
    pub lifted: u32,
}

/// The one owner of the state. Views read it, and change it only through [`Store::act`].
pub struct Store {
    pub state: State,
    /// Held money is drawn pale in this half of the blink.
    pub blink: bool,
    /// The last sentence for a screen reader.
    pub said: SharedString,
    /// Answers that have just ended: what was held and not used is given back before the eyes of the customer.
    pub settling: HashMap<MessageId, Settling>,
    /// Where the buttons stand that open a menu, so that the menu can open beside them.
    pub anchors: HashMap<&'static str, Bounds<Pixels>>,
    /// The place of the pointer when it asked for a menu.
    pub pointer: Option<Point<Pixels>>,
    /// The app is about to end and nothing may be asked any more.
    leaving: bool,
    /// The engine has closed its side.
    pub over: bool,
    engines: Engines,
    door: Option<Door>,
    clock: SharedClock,
    shell: Box<dyn Shell>,
    timers: HashMap<Timer, Task<()>>,
    blinking: Option<Task<()>>,
    tray: TrayFacts,
    _events: Option<Task<()>>,
}

impl EventEmitter<Signal> for Store {}

impl Store {
    /// Connects the state with the first engine.
    pub fn new(
        engines: Engines,
        clock: SharedClock,
        mint: Mint,
        shell: Box<dyn Shell>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            state: State::new(clock.now(), mint),
            blink: false,
            said: SharedString::default(),
            settling: HashMap::new(),
            anchors: HashMap::new(),
            pointer: None,
            leaving: false,
            over: false,
            engines,
            door: None,
            clock,
            shell,
            timers: HashMap::new(),
            blinking: None,
            tray: TrayFacts::default(),
            _events: None,
        };
        this.start_engine(cx);
        this
    }

    /// Starts an engine, or another one after the last has ended.
    pub fn start_engine(&mut self, cx: &mut Context<Self>) {
        let engines = self.engines.clone();
        self.door = engines(cx);
        self.over = self.door.is_none();
        self.take(Input::EngineGone(self.over), cx);
        cx.notify();
        let Some(events) = self.door.as_ref().map(|d| d.events.clone()) else { return };
        self._events = Some(cx.spawn(async move |this, cx| {
            while let Ok(first) = events.recv().await {
                let mut batch = vec![first];
                while batch.len() < AT_ONCE
                    && let Ok(next) = events.try_recv()
                {
                    batch.push(next);
                }
                if this.update(cx, |this, cx| batch.into_iter().for_each(|e| this.hear(e, cx))).is_err() {
                    return;
                }
            }
            // The other side is closed: the engine has finished because it was asked to, or it has fallen over.
            this.update(cx, |this, cx| {
                this.over = true;
                if !this.leaving {
                    this.take(Input::EngineGone(true), cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Keeps what was typed and tells the engine to finish. Afterwards [`Store::over`] says when it has.
    /// `false`: it was told before.
    pub fn leave(&mut self, cx: &mut Context<Self>) -> bool {
        let first = !std::mem::replace(&mut self.leaving, true);
        if first {
            self.act(Act::Leave, cx);
        }
        first
    }

    /// The customer did something.
    pub fn act(&mut self, act: Act, cx: &mut Context<Self>) {
        self.take(Input::Act(act), cx);
        cx.notify();
    }

    /// The engine reported something.
    pub fn hear(&mut self, event: Event, cx: &mut Context<Self>) {
        // While an answer is written these come thirty times a second. They change one row and nothing else.
        let grew = match &event {
            Event::Text { conversation, answer, .. } | Event::SoFar { conversation, answer, .. } => {
                let writes = self.state.conversations.get(conversation).and_then(|c| c.answer(answer));
                writes
                    .is_some_and(|a| a.phase == crate::model::Phase::Writing)
                    .then(|| Signal::Grew { conversation: conversation.clone(), answer: answer.clone() })
            }
            _ => None,
        };
        let first = matches!(event, Event::Ready(_));
        let held = match &event {
            Event::Ended { conversation, answer, .. } => {
                let running = self.state.conversations.get(conversation).and_then(|c| c.answer(answer));
                running
                    .filter(|a| a.is_running())
                    .and_then(|a| a.held)
                    .map(|h| (conversation.clone(), answer.clone(), h))
            }
            _ => None,
        };
        self.take(Input::Engine(event), cx);
        if let Some((conversation, answer, held)) = held {
            self.settle(&conversation, answer, held, cx);
        }
        if first {
            self.restore_shell();
        }
        match grew {
            Some(signal) => cx.emit(signal),
            None => cx.notify(),
        }
    }

    /// Gives back what an answer did not use, in steps that can be followed, if anybody looks.
    fn settle(&mut self, conversation: &ConversationId, id: MessageId, held: Micros, cx: &mut Context<Self>) {
        const STEP: Duration = Duration::from_millis(30);
        const STEPS: u32 = 16;
        const READ: Duration = Duration::from_secs(3);
        let state = &self.state;
        let open = state.seen && state.view == View::Chat && state.open.as_ref() == Some(conversation);
        let quick = state.quick.shown && state.quick.conversation.as_ref() == Some(conversation);
        let answer = state.conversations.get(conversation).and_then(|c| c.answer(&id));
        let Some(cost) = answer.and_then(crate::model::Answer::cost).filter(|c| *c < held && (open || quick)) else {
            return;
        };
        // Without motion the last step is there at once; the sentence stays the same.
        let lifted = if cx.reduce_motion() { STEPS } else { 0 };
        self.settling.insert(id.clone(), Settling { held, cost, lifted });
        cx.spawn(async move |this, cx| {
            for step in lifted..STEPS {
                cx.background_executor().timer(STEP).await;
                let done = this.update(cx, |this, cx| {
                    if let Some(settling) = this.settling.get_mut(&id) {
                        settling.lifted = step + 1;
                    }
                    cx.notify();
                });
                if done.is_err() {
                    return;
                }
            }
            cx.background_executor().timer(READ).await;
            this.update(cx, |this, cx| {
                this.settling.remove(&id);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn take(&mut self, input: Input, cx: &mut Context<Self>) {
        let now = self.clock.now();
        for effect in self.state.take(now, input) {
            self.carry_out(effect, cx);
        }
        self.keep_blinking(cx);
        self.show_tray();
    }

    fn carry_out(&mut self, effect: Effect, cx: &mut Context<Self>) {
        match effect {
            Effect::Engine(command) => self.send(command, cx),
            Effect::After(wait, timer) => {
                let name = timer.clone();
                let task = cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(wait).await;
                    this.update(cx, |this, cx| {
                        this.timers.remove(&timer);
                        this.take(Input::Timer(timer), cx);
                        cx.notify();
                    })
                    .ok();
                });
                self.timers.insert(name, task);
            }
            Effect::Fill(place) => cx.emit(Signal::Fill(place)),
            Effect::Focus(place) => cx.emit(Signal::Focus(place)),
            Effect::Reveal => cx.emit(Signal::Reveal),
            Effect::Raise => cx.emit(Signal::Raise),
            Effect::Copy(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            Effect::CopySecret(secret) => {
                cx.write_to_clipboard(ClipboardItem::new_string(secret.expose().to_owned()));
            }
            Effect::FocusFind => cx.emit(Signal::FocusFind),
            Effect::OpenPage(page) => cx.open_url(&page),
            Effect::Announce(words) => {
                // The same words again are news again; the live region hears only a change.
                let again = self.said.as_ref() == words;
                self.said = if again { format!("{words}\u{a0}") } else { words }.into();
            }
            Effect::Tell(say) => {
                let tag = say.conversation.as_ref().map_or("account", |c| c.as_str()).to_owned();
                cx.show_system_notification(SystemNotification {
                    tag: tag.into(),
                    title: say.title.into(),
                    body: say.text.into(),
                    actions: Vec::new(),
                });
            }
            Effect::Restyle => self.restyle(cx),
        }
    }

    fn send(&mut self, command: Command, cx: &mut Context<Self>) {
        // An engine that has ended is announced once, by the end of its events.
        let Some(door) = self.door.as_ref().filter(|_| !self.over) else { return };
        if door.commands.try_send(command).is_err() && !door.commands.is_closed() {
            // Full: the engine hangs. Saying so is better than waiting with a dead window.
            let words = self.state.words().t(
                "The app cannot reach its own engine. Close it and start it again.",
                "Aplikasi tidak bisa mencapai mesinnya sendiri. Tutup lalu buka lagi.",
            );
            let event = Event::Trouble(words.to_owned());
            let now = self.clock.now();
            let known = self.state.notice(|n| matches!(n, crate::model::Notice::Trouble(t) if t == words)).is_some();
            if !known {
                self.state.take(now, Input::Engine(event));
                cx.notify();
            }
        }
    }

    /// Theme, text size, shortcut and start at login follow the settings.
    pub fn restyle(&mut self, cx: &mut Context<Self>) {
        let settings = &self.state.settings;
        let dark = match settings.looks {
            Looks::Light => false,
            Looks::Dark => true,
            Looks::System => {
                matches!(cx.window_appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark)
            }
        };
        let look = Look::new(dark, settings.text_size);
        if cx.try_global::<Look>() != Some(&look) {
            look.install(cx);
        }
    }

    /// Switches the shortcut; the setting goes back when another program has it.
    pub fn set_shortcut(&mut self, on: bool, cx: &mut Context<Self>) {
        let worked = self.shell.set_shortcut(on);
        let mut settings = self.state.settings.clone();
        settings.quick_shortcut = on && worked;
        if on && !worked {
            let event = Event::Trouble(self.state.words().notice(&crate::model::Notice::NoShortcut));
            self.take(Input::Engine(event), cx);
        }
        self.act(Act::Set(settings), cx);
    }

    /// Switches starting at login, if the system allows it.
    pub fn set_start_at_login(&mut self, on: bool, cx: &mut Context<Self>) {
        let mut settings = self.state.settings.clone();
        settings.start_at_login = if self.shell.set_start_at_login(on) { on } else { !on };
        self.act(Act::Set(settings), cx);
    }

    /// Closing the window may leave the app running, because something else shows it.
    pub fn has_tray(&self) -> bool {
        self.shell.has_tray()
    }

    /// What was set in an earlier start must also hold outside the window.
    fn restore_shell(&mut self) {
        if self.state.settings.quick_shortcut {
            self.shell.set_shortcut(true);
        }
    }

    fn keep_blinking(&mut self, cx: &mut Context<Self>) {
        let held = self.state.running() > 0
            || (self.state.view == View::Home && self.state.account.balance.is_some_and(|b| b.running_requests > 0));
        if !held || !(self.state.seen || self.state.quick.shown) || cx.reduce_motion() {
            self.blinking = None;
            self.blink = false;
        } else if self.blinking.is_none() {
            self.blinking = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(BLINK).await;
                    let done = this.update(cx, |this, cx| {
                        this.blink = !this.blink;
                        cx.notify();
                    });
                    if done.is_err() {
                        return;
                    }
                }
            }));
        }
    }

    fn show_tray(&mut self) {
        let words = self.state.words();
        let left = self.state.account.balance.map(|b| rupiah(b.balance_idr_micro));
        let facts = TrayFacts {
            lang: words.0,
            balance: left.map(|left| format!("{left} {}", words.t("left", "tersisa"))),
            running: self.state.running(),
        };
        if facts != self.tray {
            self.shell.set_tray(&facts);
            self.tray = facts;
        }
    }
}

/// How views hold the store, with the few words they need often.
#[derive(Clone)]
pub struct Hub(pub Entity<Store>);

impl Hub {
    /// Makes the store of the app.
    pub fn new(engines: Engines, clock: SharedClock, mint: Mint, shell: Box<dyn Shell>, cx: &mut App) -> Self {
        Self(cx.new(|cx| Store::new(engines, clock, mint, shell, cx)))
    }

    /// The state to read.
    pub fn state<'a>(&self, cx: &'a App) -> &'a State {
        &self.0.read(cx).state
    }

    /// The customer did something.
    pub fn act(&self, act: Act, cx: &mut App) {
        self.0.update(cx, |store, cx| store.act(act, cx));
    }

    /// A handler for a click that does one thing.
    pub fn on<E>(&self, act: Act) -> impl Fn(&E, &mut gpui_kit::Window, &mut App) + 'static {
        let (hub, act) = (self.clone(), Rc::new(act));
        move |_, _, cx| hub.act((*act).clone(), cx)
    }
}
