use blance_money::text::rupiah;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, Window, div,
    prelude::FluentBuilder as _, px,
};

use super::composer::{Composer, LOW};
use super::icons::Icon;
use super::look::{DISPLAY_FACE, Look, TITLE_FACE, size};
use super::parts;
use super::reader::{COLUMN, Reader, SIDE};
use super::store::{Hub, Signal};
use crate::model::{Act, Overlay, Place, View};

/// The open conversation: its questions and answers, and the field below them.
pub struct Talk {
    hub: Hub,
    pub composer: Entity<Composer>,
    pub reader: Entity<Reader>,
    pub find: Entity<InputState>,
    finding: bool,
    /// The conversation, for F6.
    pub text: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Talk {
    /// The conversation of the main window.
    pub fn new(hub: Hub, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer = cx.new(|cx| Composer::new(hub.clone(), false, window, cx));
        let reader = cx.new(|cx| Reader::new(hub.clone(), false, cx));
        let find = cx.new(|cx| InputState::new(window, cx));
        let subscriptions = vec![
            cx.observe(&reader, |_, _, cx| cx.notify()),
            cx.observe_in(&hub.0, window, |this, _, window, cx| this.follow(window, cx)),
            cx.subscribe_in(&hub.0, window, |this, _, signal: &Signal, window, cx| {
                if *signal == Signal::FocusFind {
                    // The words are still there: the next letter replaces them, Enter goes on with them.
                    this.find.update(cx, |f, cx| f.select_all(window, cx));
                    this.find.focus_handle(cx).focus(window, cx);
                }
            }),
            cx.subscribe_in(&find, window, |this, field, event: &InputEvent, _, cx| match event {
                InputEvent::Change => {
                    let words = field.read(cx).value().to_string();
                    this.hub.act(Act::Find(Some(words)), cx);
                }
                InputEvent::PressEnter { shift, .. } if !field.read(cx).is_composing() => {
                    this.hub.act(Act::FindStep(if *shift { -1 } else { 1 }), cx);
                }
                _ => {}
            }),
        ];
        let text = cx.focus_handle().tab_stop(true);
        Self { hub, composer, reader, find, finding: false, text, _subscriptions: subscriptions }
    }

    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let finding = self.hub.state(cx).finding.as_ref().map(|f| f.words.clone());
        if finding.is_some() != self.finding {
            self.finding = finding.is_some();
            if let Some(words) = finding {
                self.find.update(cx, |f, cx| f.set_value(words, window, cx));
                self.find.focus_handle(cx).focus(window, cx);
            }
        }
        cx.notify();
    }

    /// The line above the text. In a small window it is also the way to the list and to the balance.
    fn head(&self, bar: bool, low: bool, cx: &App) -> Option<impl IntoElement + use<>> {
        let look = Look::of(cx);
        let state = self.hub.state(cx);
        let w = state.words();
        let c = state.current()?;
        let title = SharedString::from(c.title.clone());
        let repeats = self.reader.read(cx).repeats_title(cx);
        let left = state.account.balance.filter(|_| bar).map(|b| rupiah(b.balance_idr_micro));
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(look.s(if bar { 8.0 } else { 12.0 }))
                .h(look.s(if low { 44.0 } else { 58.0 }))
                .pl(look.s(if bar { 14.0 } else { 28.0 }))
                .pr(look.s(16.0))
                .border_b_1()
                .border_color(look.rule)
                .when(bar, |d| {
                    d.child(
                        parts::icon_button(
                            "unfold",
                            Icon::List,
                            w.t("Conversations", "Percakapan"),
                            cx,
                            |_, window, cx| window.dispatch_action(Box::new(super::window::Unfold), cx),
                        )
                        .test_support(),
                    )
                })
                .child(
                    div()
                        .id("title")
                        .role(Role::Heading)
                        .aria_level(1)
                        .aria_label(title.clone())
                        .test_support()
                        .min_w_0()
                        .truncate()
                        .text_size(look.s(size::HEAD))
                        .font_family(TITLE_FACE)
                        .font_weight(FontWeight::BOLD)
                        // The same words stand as the question right below.
                        .when(repeats, |d| d.opacity(0.0))
                        .child(title),
                )
                .when(c.read_only, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .text_size(look.s(size::NOTE))
                            .text_color(look.second)
                            .child(w.t("read only", "hanya baca")),
                    )
                })
                .child(div().flex_1())
                .when(c.cost.is_positive() && !bar, |d| {
                    let words = format!("{} {}", rupiah(c.cost), w.t("in all", "seluruhnya"));
                    d.child(div().flex_none().text_size(look.s(size::NOTE)).text_color(look.second).child(words))
                })
                .children(left.map(|left| {
                    parts::button("balance", left, parts::Weight::Quiet, cx, self.hub.on(Act::Go(View::Home)))
                        .aria_label(w.t("Your balance", "Saldo Anda"))
                        .test_support()
                }))
                .child(
                    parts::icon_button(
                        "find",
                        Icon::Search,
                        w.t("Find in this conversation", "Cari di percakapan ini"),
                        cx,
                        self.hub.on(Act::OpenFind),
                    )
                    .test_support(),
                )
                .child({
                    let (hub, id) = (self.hub.clone(), c.id.clone());
                    parts::icon_button(
                        "more",
                        Icon::More,
                        w.t("Rename, export, delete", "Ganti nama, ekspor, hapus"),
                        cx,
                        move |_, _, cx| {
                            hub.0.update(cx, |store, _| store.pointer = None);
                            hub.act(Act::Show(Overlay::Actions(id.clone())), cx);
                        },
                    )
                    .relative()
                    .child(parts::anchor("more", &self.hub))
                    .test_support()
                }),
        )
    }

    fn find_bar(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let look = Look::of(cx);
        let state = self.hub.state(cx);
        let w = state.words();
        let finding = state.finding.as_ref()?;
        let words = match (finding.words.trim().is_empty(), finding.hits.len()) {
            (true, _) => String::new(),
            (false, 0) => w.t("Not found", "Tidak ditemukan").to_owned(),
            (false, count) => format!("{} {} {count}", finding.at + 1, w.t("of", "dari")),
        };
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(look.s(8.0))
                .px(look.s(28.0))
                .py(look.s(8.0))
                .bg(look.wall)
                .child(
                    parts::field(cx).flex_1().child(
                        Input::new(&self.find)
                            .appearance(false)
                            .aria_label(w.t("Find", "Cari"))
                            .text_size(look.s(size::BODY)),
                    ),
                )
                .child(
                    div()
                        .id("hits")
                        .role(Role::Status)
                        .aria_label(SharedString::from(words.clone()))
                        .test_support()
                        .min_w(look.s(90.0))
                        .text_size(look.s(size::NOTE))
                        .text_color(look.second)
                        .child(words),
                )
                .child(parts::icon_button(
                    "hit-before",
                    Icon::Left,
                    w.t("The one before", "Yang sebelumnya"),
                    cx,
                    self.hub.on(Act::FindStep(-1)),
                ))
                .child(parts::icon_button(
                    "hit-after",
                    Icon::Right,
                    w.t("The next one", "Yang berikutnya"),
                    cx,
                    self.hub.on(Act::FindStep(1)),
                ))
                .child(parts::icon_button(
                    "find-close",
                    Icon::Close,
                    w.t("Close", "Tutup"),
                    cx,
                    self.hub.on(Act::Find(None)),
                )),
        )
    }

    /// The field without a conversation: large and calm, with the saved presets as a start.
    fn empty(&self, low: bool, cx: &App) -> impl IntoElement + use<> {
        let look = Look::of(cx);
        let state = self.hub.state(cx);
        let w = state.words();
        let place = Place::New;
        let chosen = state.preset(&place).map(|p| p.id.clone());
        let presets: Vec<AnyElement> = state
            .presets
            .iter()
            .take(5)
            .enumerate()
            .map(|(n, p)| {
                let on = chosen.as_ref() == Some(&p.id);
                let preset = (!on).then(|| p.id.clone());
                parts::choice(
                    ("start", n),
                    p.name.clone(),
                    on,
                    cx,
                    self.hub.on(Act::PickPreset { place: place.clone(), preset }),
                )
                .into_any_element()
            })
            .collect();
        // Nobody has a preset on the first day. Then these show what can be asked; they only fill the field.
        let ideas = [
            w.t("Explain some code", "Jelaskan sebuah kode"),
            w.t("Translate a text", "Terjemahkan sebuah teks"),
            w.t("Write a short mail", "Tulis surel singkat"),
        ];
        let starts = [
            w.t(
                "Explain what this code does, step by step:\n\n",
                "Jelaskan apa yang dilakukan kode ini, langkah demi langkah:\n\n",
            ),
            w.t("Translate this into Indonesian:\n\n", "Terjemahkan ini ke bahasa Inggris:\n\n"),
            w.t("Write a short, friendly mail about this: ", "Tulis surel singkat dan ramah tentang ini: "),
        ];
        let typed = state.draft(&place).is_some_and(|d| !d.is_empty());
        let ideas: Vec<AnyElement> = ideas
            .into_iter()
            .zip(starts)
            .enumerate()
            .filter(|_| presets.is_empty() && state.ready && !typed)
            .map(|(n, (name, text))| {
                parts::choice(("idea", n), name, false, cx, self.hub.on(Act::Suggest(text.to_owned())))
                    .role(Role::Button)
                    .test_support()
                    .into_any_element()
            })
            .collect();
        let starts: Vec<AnyElement> = presets.into_iter().chain(ideas).collect();
        div().size_full().flex().flex_col().justify_center().child(
            div()
                .w_full()
                .max_w(look.s(COLUMN + 64.0))
                .mx_auto()
                .px(look.s(32.0))
                .pb(look.s(if low { 8.0 } else { 110.0 }))
                .flex()
                .flex_col()
                .gap(look.s(18.0))
                .child(
                    div()
                        .text_size(look.s(if low { size::TITLE } else { size::START }))
                        .line_height(look.s(if low { 30.0 } else { 48.0 }))
                        .font_family(if low { TITLE_FACE } else { DISPLAY_FACE })
                        .font_weight(FontWeight::BOLD)
                        .child(w.t("What would you like to know?", "Apa yang ingin Anda ketahui?")),
                )
                .child(self.composer.clone())
                .when(!starts.is_empty() && !low, |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(look.s(8.0))
                            .child(
                                div()
                                    .pr(look.s(4.0))
                                    .text_size(look.s(size::NOTE))
                                    .text_color(look.second)
                                    .child(w.t("Start with", "Mulai dengan")),
                            )
                            .children(starts),
                    )
                }),
        )
    }
}

impl Render for Talk {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let low = window.viewport_size().height < look.s(LOW);
        let bar = low && super::window::is_narrow(window);
        let state = self.hub.state(cx);
        let w = state.words();
        let Some(c) = state.current() else { return self.empty(low, cx).into_any_element() };
        let loading = !c.loaded;
        let scroller = self.reader.read(cx).scroller.clone();
        let away = scroller.read(cx).is_scrolled_up();
        div()
            .size_full()
            .flex()
            .flex_col()
            .children(self.head(bar, low, cx))
            .children(self.find_bar(cx))
            .child(
                div()
                    .id("text")
                    .track_focus(&self.text)
                    .flex_1()
                    .min_h_0()
                    .when(loading, |d| {
                        d.child(
                            div()
                                .p(look.s(32.0))
                                .text_color(look.second)
                                .child(w.t("Reading\u{2026}", "Membaca\u{2026}")),
                        )
                    })
                    .relative()
                    .when(!loading, |d| d.child(self.reader.clone()))
                    .when(away, |d| {
                        let button = parts::button(
                            "to-end",
                            w.t("To the end", "Ke akhir"),
                            parts::Weight::Plain,
                            cx,
                            move |_, _, cx| {
                                scroller.update(cx, |s, cx| s.scroll_to_end(cx));
                            },
                        );
                        let button = button.test_support().bg(look.slab).child(Icon::Down.draw(look.s(11.0), look.ink));
                        d.child(
                            div()
                                .absolute()
                                .bottom(look.s(10.0))
                                .w_full()
                                .max_w(look.s(COLUMN + 64.0))
                                .right_0()
                                .left_0()
                                .mx_auto()
                                .px(look.s(SIDE))
                                .flex()
                                // In the gap of a receipt, not on its buttons.
                                .justify_center()
                                .child(button),
                        )
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .w_full()
                    .max_w(look.s(COLUMN + 64.0))
                    .mx_auto()
                    .px(look.s(if low { 16.0 } else { SIDE }))
                    .pb(look.s(if low { 8.0 } else { 20.0 }))
                    .pt(px(4.0))
                    .child(self.composer.clone()),
            )
            .into_any_element()
    }
}
