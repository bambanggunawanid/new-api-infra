use gpui_kit::component::{input::InputEvent, live_region::LiveRegion};
use gpui_kit::{
    App, AppContext as _, Bounds, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Role, StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _,
    Window, WindowBounds, WindowDecorations, WindowKind, WindowOptions, div, point, prelude::FluentBuilder as _, px,
    size as area,
};

use super::composer::Composer;
use super::look::{Look, TEXT_FACE, size};
use super::mark;
use super::panel::Panel;
use super::parts::{self, Weight};
use super::reader::Reader;
use super::store::Hub;
use super::window::{Escape, New};
use crate::model::{Act, Overlay, Place};

const WIDE: f32 = 680.0;
const HIGH: f32 = 480.0;
/// Only the field, before anything was asked.
const LOW: f32 = 172.0;

/// The quick window: one field, the cost, the answer in place.
pub struct QuickWindow {
    hub: Hub,
    pub composer: Entity<Composer>,
    reader: Entity<Reader>,
    panel: Entity<Panel>,
    tall: bool,
    _subscriptions: Vec<Subscription>,
}

impl QuickWindow {
    /// The content of the quick window.
    pub fn new(hub: Hub, window: &mut Window, cx: &mut Context<Self>) -> Self {
        hub.act(Act::QuickShown, cx);
        let composer = cx.new(|cx| Composer::new(hub.clone(), true, window, cx));
        let reader = cx.new(|cx| Reader::new(hub.clone(), true, cx));
        let panel = cx.new(|cx| Panel::new(hub.clone(), true, window, cx));
        let text = composer.read(cx).text.clone();
        let subscriptions = vec![
            cx.observe_in(&hub.0, window, |this, _, window, cx| {
                this.fit(window, cx);
                cx.notify();
            }),
            cx.subscribe_in(&text, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::Change = event {
                    this.fit(window, cx);
                }
            }),
        ];
        text.focus_handle(cx).focus(window, cx);
        let mut this = Self { hub, composer, reader, panel, tall: false, _subscriptions: subscriptions };
        this.fit(window, cx);
        this
    }

    /// Small until there is something to read or to choose.
    fn fit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.hub.state(cx);
        let tall = state.quick.conversation.is_some() || self.shows_panel(cx) || state.blocked().is_some();
        if tall != self.tall {
            self.tall = tall;
            let look = Look::of(cx);
            window.resize(area(look.s(WIDE), look.s(if tall { HIGH } else { LOW })));
        }
    }

    fn shows_panel(&self, cx: &App) -> bool {
        self.hub.state(cx).overlay.as_ref().is_some_and(Overlay::in_quick)
    }

    /// Hides the window. An answer that is being written goes on in the conversation.
    fn hide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Escape belongs to an input method that is putting a letter together.
        if self.composer.read(cx).text.read(cx).is_composing() || self.panel.read(cx).is_composing(cx) {
            return;
        }
        if self.shows_panel(cx) {
            self.hub.act(Act::Close, cx);
            return;
        }
        self.hub.act(Act::QuickHidden, cx);
        window.remove_window();
    }
}

impl Render for QuickWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        window.set_rem_size(look.s(16.0));
        let store = self.hub.0.read(cx);
        let (state, said) = (&store.state, store.said.clone());
        let w = state.words();
        let id = state.target(&Place::Quick).map(|c| c.id.clone());
        let hub = self.hub.clone();
        let has_panel = self.shows_panel(cx);
        div()
            .id("quick")
            .role(Role::Dialog)
            .aria_label(w.t("Quick question", "Pertanyaan cepat"))
            .test_support()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(look.slab)
            .text_color(look.ink)
            .font_family(TEXT_FACE)
            .text_size(look.s(size::BODY))
            .border_2()
            .border_color(look.ink)
            .on_action(cx.listener(|this, _: &Escape, window, cx| this.hide(window, cx)))
            .on_action(cx.listener(|this, _: &New, _, cx| this.hub.act(Act::QuickNew, cx)))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(look.s(9.0))
                    .px(look.s(14.0))
                    .h(look.s(38.0))
                    .bg(look.wall)
                    .child(mark::brand(look.s(17.0), cx))
                    .child(
                        div()
                            .flex_1()
                            .text_size(look.s(size::NOTE))
                            .text_color(look.second)
                            .child(w.t("Esc hides this window", "Esc menyembunyikan jendela ini")),
                    )
                    .children(id.map(|id| {
                        div()
                            .flex()
                            .gap(look.s(16.0))
                            .child(
                                parts::button(
                                    "quick-new",
                                    w.t("New question", "Pertanyaan baru"),
                                    Weight::Quiet,
                                    cx,
                                    self.hub.on(Act::QuickNew),
                                )
                                .test_support(),
                            )
                            .child(
                                parts::button(
                                    "open-in-app",
                                    w.t("Open in app", "Buka di aplikasi"),
                                    Weight::Quiet,
                                    cx,
                                    move |_, window, cx| {
                                        hub.act(Act::Open(id.clone()), cx);
                                        hub.act(Act::QuickHidden, cx);
                                        super::show_main(&hub, cx);
                                        window.remove_window();
                                    },
                                )
                                .test_support(),
                            )
                    })),
            )
            .when(state.quick.conversation.is_some(), |d| {
                d.child(div().id("quick-answer").flex_1().min_h_0().child(self.reader.clone()))
            })
            .child(div().flex_none().p(look.s(12.0)).child(self.composer.clone()))
            .when(has_panel, |d| d.child(self.panel.clone()))
            // Read aloud, never seen: that the answer is complete and what it cost.
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .size(px(1.0))
                    .overflow_hidden()
                    .opacity(0.0)
                    .child(LiveRegion::new("quick-said", said)),
            )
    }
}

/// How the quick window is opened: near the top of the active screen, without a frame, above other windows.
pub fn options(cx: &App) -> WindowOptions {
    let look = Look::of(cx);
    let wide = look.s(WIDE);
    let screen = cx.primary_display().map(|d| d.bounds());
    let origin = screen.map_or(point(px(200.0), px(120.0)), |s| {
        point(s.origin.x + (s.size.width - wide) / 2.0, s.origin.y + s.size.height * 0.18)
    });
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(origin, area(wide, look.s(LOW))))),
        titlebar: None,
        // On X11 a popup never gets the keyboard, and a window to type in without it is useless.
        kind: if cfg!(target_os = "linux") { WindowKind::Normal } else { WindowKind::PopUp },
        window_decorations: Some(WindowDecorations::Client),
        is_resizable: false,
        is_minimizable: false,
        app_id: Some(crate::shell::APP_ID.to_owned()),
        ..WindowOptions::default()
    }
}
