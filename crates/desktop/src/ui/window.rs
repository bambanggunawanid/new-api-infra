use gpui_kit::component::live_region::LiveRegion;
use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, InteractiveElement as _, IntoElement,
    KeyBinding, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription,
    TestSupportExt as _, Window, actions, div, prelude::FluentBuilder as _, px,
};

use super::home::Home;
use super::keys::Keys;
use super::look::{Look, TEXT_FACE, size};
use super::panel::Panel;
use super::settings::SettingsPage;
use super::side::{self, Side};
use super::store::{Hub, Signal};
use super::talk::Talk;
use super::welcome::Welcome;
use super::{notices, parts};
use crate::model::{Act, ConversationId, Overlay, State, View};

/// Below this width the left column folds away.
const FOLD: f32 = 900.0;

actions!(
    blance,
    [
        /// New conversation.
        New,
        /// Close the window; the app stays when a tray shows it.
        CloseWindow,
        Quit,
        /// Search conversations and commands.
        Search,
        FindHere,
        NextConversation,
        LastConversation,
        ChooseModel,
        AttachFiles,
        CopyLastAnswer,
        CopyLastCode,
        SwitchLooks,
        Larger,
        Smaller,
        NormalSize,
        OpenSettings,
        ShowShortcuts,
        NextPart,
        LastPart,
        /// Shows the left column in a narrow window, or folds it away.
        Unfold,
        ListDown,
        ListUp,
        ListPageDown,
        ListPageUp,
        ListFirst,
        ListLast,
        /// The next line with Tab; after the last one the keyboard goes on to what follows the list.
        ListTab,
        ListTabBack,
        ListOpen,
        /// What can be done with the conversation the keyboard stands on.
        ListActions,
        /// Stop the answer, or close what is open.
        Escape
    ]
);

/// Opens the conversation with this number in the list.
#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = blance, no_json)]
pub struct OpenNumber(pub usize);

/// A shortcut with the main key of the platform: Cmd on macOS, Ctrl elsewhere.
macro_rules! main_key {
    ($rest:literal) => {
        if cfg!(target_os = "macos") { concat!("cmd-", $rest) } else { concat!("ctrl-", $rest) }
    };
}

/// Binds every shortcut of the specification.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(main_key!("n"), New, None),
        KeyBinding::new(main_key!("w"), CloseWindow, None),
        KeyBinding::new(main_key!("q"), Quit, None),
        KeyBinding::new(main_key!("k"), Search, None),
        KeyBinding::new(main_key!("f"), FindHere, None),
        KeyBinding::new("ctrl-tab", NextConversation, None),
        KeyBinding::new("ctrl-shift-tab", LastConversation, None),
        KeyBinding::new(main_key!("shift-m"), ChooseModel, None),
        KeyBinding::new(main_key!("shift-a"), AttachFiles, None),
        KeyBinding::new(main_key!("shift-c"), CopyLastAnswer, None),
        KeyBinding::new(main_key!("shift-k"), CopyLastCode, None),
        KeyBinding::new(main_key!("shift-l"), SwitchLooks, None),
        KeyBinding::new(main_key!("="), Larger, None),
        KeyBinding::new(main_key!("+"), Larger, None),
        KeyBinding::new(main_key!("-"), Smaller, None),
        KeyBinding::new(main_key!("0"), NormalSize, None),
        KeyBinding::new(main_key!(","), OpenSettings, None),
        KeyBinding::new(main_key!("/"), ShowShortcuts, None),
        KeyBinding::new("f6", NextPart, None),
        KeyBinding::new("shift-f6", LastPart, None),
        KeyBinding::new("escape", Escape, None),
        // Text fields take some of these for themselves; inside the app the shortcuts of the app win.
        KeyBinding::new(main_key!("f"), FindHere, Some("Input")),
        KeyBinding::new(main_key!("k"), Search, Some("Input")),
        KeyBinding::new(main_key!("/"), ShowShortcuts, Some("Input")),
        KeyBinding::new("escape", Escape, Some("Input")),
        KeyBinding::new("down", ListDown, Some(side::KEYS)),
        KeyBinding::new("up", ListUp, Some(side::KEYS)),
        KeyBinding::new("pagedown", ListPageDown, Some(side::KEYS)),
        KeyBinding::new("pageup", ListPageUp, Some(side::KEYS)),
        KeyBinding::new("home", ListFirst, Some(side::KEYS)),
        KeyBinding::new("end", ListLast, Some(side::KEYS)),
        KeyBinding::new("tab", ListTab, Some(side::KEYS)),
        KeyBinding::new("shift-tab", ListTabBack, Some(side::KEYS)),
        KeyBinding::new("enter", ListOpen, Some(side::KEYS)),
        KeyBinding::new("space", ListOpen, Some(side::KEYS)),
        KeyBinding::new("shift-f10", ListActions, Some(side::KEYS)),
        KeyBinding::new("menu", ListActions, Some(side::KEYS)),
    ]);
    let numbers = [
        main_key!("1"),
        main_key!("2"),
        main_key!("3"),
        main_key!("4"),
        main_key!("5"),
        main_key!("6"),
        main_key!("7"),
        main_key!("8"),
        main_key!("9"),
    ];
    cx.bind_keys(numbers.into_iter().enumerate().map(|(n, keys)| KeyBinding::new(keys, OpenNumber(n), None)));
}

/// The width of everything right of the left column.
pub fn pane_width(window: &Window, look: &Look) -> f32 {
    let all = window.viewport_size().width;
    if all < px(FOLD) { all.as_f32() } else { (all - look.s(side::WIDTH)).as_f32() }
}

/// The left column does not fit beside the page.
pub fn is_narrow(window: &Window) -> bool {
    window.viewport_size().width < px(FOLD)
}

/// The main window.
pub struct MainWindow {
    hub: Hub,
    pub side: Entity<Side>,
    pub talk: Entity<Talk>,
    home: Entity<Home>,
    keys: Entity<Keys>,
    settings: Entity<SettingsPage>,
    welcome: Entity<Welcome>,
    panel: Entity<Panel>,
    /// The left column is open over the page, in a narrow window.
    unfolded: bool,
    shows: (View, Option<ConversationId>),
    /// Holds the keyboard when nothing else does.
    keyboard: FocusHandle,
    /// The page beside the list, for F6.
    page: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl MainWindow {
    /// Everything in the main window.
    pub fn new(hub: Hub, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&hub.0, |this, hub, cx| {
                // Whoever chose something in the unfolded column wants to see it.
                let state = &hub.read(cx).state;
                let now = (state.view, state.open.clone());
                if now != this.shows {
                    this.shows = now;
                    this.unfolded = false;
                }
                cx.notify();
            }),
            cx.subscribe_in(&hub.0, window, |_, _, signal: &Signal, window, _| {
                if *signal == Signal::Raise {
                    window.activate_window();
                }
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                this.hub.act(Act::Seen(window.is_window_active()), cx);
            }),
            // A button that was pressed can be gone in the next moment, and the keyboard with it.
            cx.on_focus_lost(window, |this, window, cx| this.take_keyboard(window, cx)),
            cx.observe_window_appearance(window, |this, _, cx| this.hub.0.update(cx, |store, cx| store.restyle(cx))),
        ];
        let this = Self {
            side: cx.new(|cx| Side::new(hub.clone(), cx)),
            talk: cx.new(|cx| Talk::new(hub.clone(), window, cx)),
            home: cx.new(|cx| Home::new(hub.clone(), cx)),
            keys: cx.new(|cx| Keys::new(hub.clone(), window, cx)),
            settings: cx.new(|cx| SettingsPage::new(hub.clone(), cx)),
            welcome: cx.new(|cx| Welcome::new(hub.clone(), cx)),
            panel: cx.new(|cx| Panel::new(hub.clone(), false, window, cx)),
            hub,
            unfolded: false,
            shows: (View::Chat, None),
            keyboard: cx.focus_handle(),
            page: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        let field = this.talk.read(cx).composer.read(cx).text.focus_handle(cx);
        field.focus(window, cx);
        this
    }

    /// The first start, before anybody signed in and before there is anything to read.
    fn is_new(state: &State) -> bool {
        state.ready
            && state.conversations.is_empty()
            && matches!(state.account.session, crate::model::Session::SignedOut | crate::model::Session::Ended)
    }

    /// Gives the keyboard to the field, or on other pages to the window itself, so that every shortcut works.
    fn take_keyboard(&self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.hub.state(cx);
        let quick = state.overlay.as_ref().is_some_and(Overlay::in_quick);
        if state.view == View::Chat && (quick || state.overlay.is_none()) && !Self::is_new(state) {
            let field = self.talk.read(cx).composer.read(cx).text.focus_handle(cx);
            field.focus(window, cx);
        } else {
            self.keyboard.focus(window, cx);
        }
    }

    fn act(&self, act: Act, cx: &mut Context<Self>) {
        self.hub.act(act, cx);
    }

    /// An input method is putting a letter together in some field. Escape and Enter belong to it then.
    fn is_composing(&self, cx: &App) -> bool {
        let talk = self.talk.read(cx);
        talk.composer.read(cx).text.read(cx).is_composing()
            || talk.find.read(cx).is_composing()
            || self.panel.read(cx).is_composing(cx)
            || self.keys.read(cx).is_composing(cx)
    }

    fn escape(&mut self, cx: &mut Context<Self>) {
        if self.is_composing(cx) {
            return;
        }
        let state = self.hub.state(cx);
        let busy = state.current().filter(|c| c.is_running()).map(|c| c.id.clone());
        let place = state.place();
        let edits = state.draft(&place).is_some_and(|d| d.edits.is_some());
        let act = match busy {
            _ if self.unfolded => {
                self.unfolded = false;
                cx.notify();
                return;
            }
            _ if state.overlay.as_ref().is_some_and(|o| !o.in_quick()) || state.finding.is_some() => Act::Close,
            Some(id) if state.view == View::Chat => Act::Stop(id),
            _ if edits => Act::CancelEdit(place),
            _ if state.view != View::Chat => Act::Go(View::Chat),
            _ => return,
        };
        self.act(act, cx);
    }

    /// F6 goes round between the parts that can be seen: the list, then the conversation and the field, or the page.
    fn step(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let talk = self.talk.read(cx);
        let field = talk.composer.read(cx).text.focus_handle(cx);
        let state = self.hub.state(cx);
        let mut stops = Vec::with_capacity(3);
        if !is_narrow(window) || self.unfolded {
            stops.push(self.side.read(cx).list.clone());
        }
        match (state.view, state.open.is_some()) {
            (View::Chat, true) => stops.extend([talk.text.clone(), field]),
            (View::Chat, false) => stops.push(field),
            _ => stops.push(self.page.clone()),
        }
        let count = stops.len();
        let next = match stops.iter().position(|s| s.contains_focused(window, cx)) {
            None if by > 0 => 0,
            Some(at) if by > 0 => (at + 1) % count,
            at => (at.unwrap_or(0) + count - 1) % count,
        };
        if let Some(stop) = stops.get(next) {
            stop.focus(window, cx);
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        super::close_main(&self.hub, window, cx);
    }
}

impl Render for MainWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        window.set_rem_size(look.s(16.0));
        let store = self.hub.0.read(cx);
        let (state, said) = (&store.state, store.said.clone());
        let narrow = is_narrow(window);
        // In a small window every line counts: the head of the conversation has these ways as well.
        let low = window.viewport_size().height < look.s(super::composer::LOW);
        let bar = narrow && !(low && state.view == View::Chat && state.open.is_some());
        let w = state.words();
        let new = Self::is_new(state);
        let page = match state.view {
            View::Chat => self.talk.clone().into_any_element(),
            View::Home => self.home.clone().into_any_element(),
            View::Keys => self.keys.clone().into_any_element(),
            View::Settings => self.settings.clone().into_any_element(),
        };
        let balance = state
            .account
            .balance
            .map(|b| format!("{} {}", blance_money::text::rupiah(b.balance_idr_micro), w.t("left", "tersisa")));
        let current = state.place();
        let has_panel = state.overlay.as_ref().is_some_and(|o| !o.in_quick());
        let left_of_cap = state.spending_key().map(|k| {
            format!("{} {}", blance_money::text::rupiah(k.left_idr_micro), w.t("to its cap", "sampai batasnya"))
        });
        let (lasting, brief) = (notices::lasting(&self.hub, cx), notices::brief(&self.hub, cx));
        let width = look.s(side::WIDTH);
        div()
            .id("window")
            .track_focus(&self.keyboard)
            .size_full()
            .relative()
            .flex()
            .bg(look.slab)
            .text_color(look.ink)
            .font_family(TEXT_FACE)
            .text_size(look.s(size::BODY))
            .on_action(cx.listener(|this, _: &New, _, cx| this.act(Act::New, cx)))
            .on_action(cx.listener(|this, _: &CloseWindow, window, cx| this.close(window, cx)))
            .on_action(cx.listener(|this, _: &Search, _, cx| this.act(Act::Show(Overlay::Palette), cx)))
            .on_action(cx.listener(|this, _: &FindHere, _, cx| this.act(Act::OpenFind, cx)))
            .on_action(cx.listener(|this, _: &NextConversation, _, cx| this.act(Act::OpenNext(1), cx)))
            .on_action(cx.listener(|this, _: &LastConversation, _, cx| this.act(Act::OpenNext(-1), cx)))
            .on_action(cx.listener(|this, n: &OpenNumber, _, cx| this.act(Act::OpenNumber(n.0), cx)))
            .on_action(cx.listener(move |this, _: &ChooseModel, _, cx| {
                this.act(Act::Show(Overlay::Models(current.clone())), cx);
            }))
            .on_action(cx.listener(|this, _: &AttachFiles, _, cx| {
                this.talk.read(cx).composer.clone().update(cx, |c, cx| c.choose_files(cx));
            }))
            .on_action(cx.listener(|this, _: &CopyLastAnswer, _, cx| this.act(Act::CopyLast, cx)))
            .on_action(cx.listener(|this, _: &CopyLastCode, _, cx| this.act(Act::CopyCode, cx)))
            .on_action(
                cx.listener(|this, _: &SwitchLooks, _, cx| this.act(State::other_looks(Look::of(cx).is_dark()), cx)),
            )
            .on_action(cx.listener(|this, _: &Larger, _, cx| this.act(Act::TextSize(1), cx)))
            .on_action(cx.listener(|this, _: &Smaller, _, cx| this.act(Act::TextSize(-1), cx)))
            .on_action(cx.listener(|this, _: &NormalSize, _, cx| this.act(Act::TextSize(0), cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, _, cx| this.act(Act::Go(View::Settings), cx)))
            .on_action(cx.listener(|this, _: &ShowShortcuts, _, cx| this.act(Act::Show(Overlay::Shortcuts), cx)))
            .on_action(cx.listener(|this, _: &NextPart, window, cx| this.step(1, window, cx)))
            .on_action(cx.listener(|this, _: &LastPart, window, cx| this.step(-1, window, cx)))
            .on_action(cx.listener(|this, _: &Escape, _, cx| this.escape(cx)))
            .on_action(cx.listener(|this, _: &Unfold, _, cx| {
                this.unfolded = !this.unfolded;
                cx.notify();
            }))
            .when(new, |d| d.child(self.welcome.clone()))
            .when(!new, |d| {
                d.when(!narrow, |d| d.child(side::cached(&self.side, width, window))).child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .flex()
                        .flex_col()
                        .when(bar, |d| {
                            d.child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .justify_between()
                                    .h(look.s(44.0))
                                    .px(look.s(28.0))
                                    .bg(look.wall)
                                    .child(
                                        parts::button(
                                            "unfold",
                                            w.t("Conversations", "Percakapan"),
                                            parts::Weight::Quiet,
                                            cx,
                                            |_, window, cx| window.dispatch_action(Box::new(Unfold), cx),
                                        )
                                        .test_support(),
                                    )
                                    // The balance and what the key may still spend never fold away.
                                    .child(div().flex_1())
                                    .children(left_of_cap.map(|left| {
                                        div()
                                            .mr(look.s(18.0))
                                            .text_size(look.s(size::NOTE))
                                            .text_color(look.second)
                                            .child(left)
                                    }))
                                    .children(balance.map(|left| {
                                        parts::button(
                                            "balance",
                                            left,
                                            parts::Weight::Quiet,
                                            cx,
                                            self.hub.on(Act::Go(View::Home)),
                                        )
                                        .test_support()
                                    })),
                            )
                        })
                        .children(lasting)
                        .child(div().id("page").track_focus(&self.page).flex_1().min_h_0().child(page)),
                )
            })
            .when(narrow && self.unfolded && !new, |d| {
                d.child(
                    div()
                        .id("fold")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .bg(gpui_kit::black().opacity(0.3))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.unfolded = false;
                            cx.notify();
                        }))
                        .child(div().h_full().w(width).child(self.side.clone())),
                )
            })
            .children(brief)
            .when(has_panel, |d| d.child(self.panel.clone()))
            // Read aloud, never seen: that an answer is complete and what it cost.
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .size(px(1.0))
                    .overflow_hidden()
                    .opacity(0.0)
                    .child(LiveRegion::new("said", said)),
            )
    }
}
