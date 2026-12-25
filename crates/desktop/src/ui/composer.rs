use blance_money::text::rupiah;
use blance_tiles::Fill;
use gpui_kit::base::A11yDisabledExt as _;
use gpui_kit::component::input::{InputEvent, MoveUp, RopeExt as _, Textarea, TextareaState};
use gpui_kit::{
    App, AppContext as _, ClipboardEntry, Context, Entity, ExternalPaths, Focusable as _, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement, PathPromptOptions, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, Window, div,
    prelude::FluentBuilder as _, px,
};

use super::icons::Icon;
use super::look::{Look, size};
use super::store::{Hub, Signal};
use super::{parts, tiles};
use crate::model::{Act, Blocked, Overlay, Place, SignIn};

/// Windows lower than this, at the normal text size, give their height to the answer.
pub const LOW: f32 = 640.0;

/// The field where a question is written, with everything that decides what it costs.
pub struct Composer {
    hub: Hub,
    /// The place it writes for. The one in the main window follows the open conversation.
    place: Place,
    quick: bool,
    pub text: Entity<TextareaState>,
    /// Enter sends, as the field was last told.
    enter_sends: bool,
    /// The words in the empty field, as it was last told.
    hint: &'static str,
    /// The least and the most lines, as the field was last told.
    lines: (usize, usize),
    _subscriptions: Vec<Subscription>,
}

impl Composer {
    /// A field for the main window, or for the quick window.
    pub fn new(hub: Hub, quick: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let place = if quick { Place::Quick } else { hub.state(cx).place() };
        let enter_sends = hub.state(cx).settings.enter_sends;
        let text = cx.new(|cx| {
            let state = TextareaState::new(window, cx).auto_grow(1, 10);
            state.submit_on_enter(enter_sends)
        });
        let subscriptions = vec![
            cx.subscribe_in(&text, window, Self::typed),
            cx.subscribe_in(&hub.0, window, |this, _, signal: &Signal, window, cx| {
                let (Signal::Fill(place) | Signal::Focus(place)) = signal else { return };
                // Signals arrive before the news that another conversation is open.
                this.follow(window, cx);
                if *place == this.place {
                    match signal {
                        Signal::Fill(_) => this.fill(window, cx),
                        _ => this.focus(window, cx),
                    }
                }
            }),
            cx.observe_in(&hub.0, window, |this, _, window, cx| this.follow(window, cx)),
        ];
        let mut this =
            Self { hub, place, quick, text, enter_sends, hint: "", lines: (1, 10), _subscriptions: subscriptions };
        this.fill(window, cx);
        this
    }

    /// Puts the cursor into the field, behind what is there.
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.text.update(cx, |t, cx| {
            let end = t.text().offset_to_position(t.text().len());
            t.set_cursor_position(end, window, cx);
        });
    }

    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.hub.state(cx);
        let (place, enter_sends) = (state.place(), state.settings.enter_sends);
        if !self.quick && place != self.place {
            self.place = place;
            self.fill(window, cx);
        }
        if enter_sends != self.enter_sends {
            self.enter_sends = enter_sends;
            self.text.update(cx, |t, cx| t.set_submit_on_enter(enter_sends, cx));
        }
        cx.notify();
    }

    fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.hub.state(cx).draft(&self.place).map(|d| d.text.clone()).unwrap_or_default();
        self.text.update(cx, |t, cx| {
            if t.value().as_ref() != text {
                t.set_value(text, window, cx);
            }
        });
        if self.text.focus_handle(cx).is_focused(window) {
            self.focus(window, cx);
        }
    }

    fn typed(&mut self, text: &Entity<TextareaState>, event: &InputEvent, _: &mut Window, cx: &mut Context<Self>) {
        match event {
            InputEvent::Change => {
                let text = text.read(cx).value().to_string();
                self.hub.act(Act::Type { place: self.place.clone(), text }, cx);
            }
            // The other way round Enter is a new line and Shift+Enter arrives here.
            InputEvent::PressEnter { shift, .. } if *shift != self.enter_sends => self.send(cx),
            _ => {}
        }
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let composing = self.text.read(cx).is_composing();
        if !composing {
            self.hub.act(Act::Send(self.place.clone()), cx);
        }
    }

    /// Asks the system for files and attaches them.
    pub fn choose_files(&self, cx: &mut App) {
        choose_files(self.hub.clone(), self.place.clone(), cx);
    }

    /// Up in an empty field takes the last question back for a change.
    fn up(&mut self, cx: &mut Context<Self>) {
        // Files that wait in the field belong to the next question. They must not disappear behind an old one.
        let files = self.hub.state(cx).draft(&self.place).is_some_and(|d| !d.files.is_empty());
        if self.text.read(cx).value().is_empty() && !files {
            self.hub.act(Act::EditLast(self.place.clone()), cx);
            cx.stop_propagation();
        }
    }

    fn files(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let look = Look::of(cx);
        let state = self.hub.state(cx);
        let files = state.draft(&self.place).map(|d| d.files.clone()).filter(|f| !f.is_empty())?;
        let w = state.words();
        Some(div().flex().flex_wrap().gap(look.s(6.0)).children(files.into_iter().enumerate().map(|(index, file)| {
            let name = format!("{} {}", w.t("Remove", "Hapus"), file.name);
            super::question::file(&file, w, cx).child(
                parts::press(
                    ("detach", index),
                    name,
                    cx,
                    self.hub.on(Act::Detach { place: self.place.clone(), index }),
                )
                .test_support()
                .child(Icon::Close.draw(look.s(10.0), look.second)),
            )
        })))
    }

    /// The most it could cost, before it is sent. The number belongs to exactly this text or is drawn pale. When there is
    /// not that much, it says so before the server has to.
    fn cost(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let look = Look::of(cx);
        let state = self.hub.state(cx);
        let draft = state.draft(&self.place).filter(|d| !d.is_empty() && state.blocked().is_none())?;
        let w = state.words();
        let short = state.short(&self.place);
        let words = match (short, draft.most) {
            (Some(s), _) => {
                let left = if s.by_cap { w.t("the key has", "sisa kunci") } else { w.t("you have", "saldo bebas") };
                format!("{} {}, {left} {}", w.t("Needs up to", "Perlu sampai"), rupiah(s.most), rupiah(s.left))
            }
            (None, Some((_, most))) => format!("{} {}", w.t("At most", "Paling banyak"), rupiah(most)),
            (None, None) => w.t("Counting the cost\u{2026}", "Menghitung biaya\u{2026}").to_owned(),
        };
        let fill = if short.is_some() { Fill::Stopped } else { Fill::Loose };
        Some(
            div()
                .id("most")
                .role(Role::Status)
                .aria_label(SharedString::from(words.clone()))
                .test_support()
                .flex()
                .items_center()
                .gap(look.s(7.0))
                .when(!draft.most_is_fresh(), |d| d.opacity(0.55))
                .child(tiles::icon(fill, look.s(14.0), cx))
                .child(div().text_size(look.s(size::NOTE)).font_weight(FontWeight::SEMIBOLD).child(words)),
        )
    }

    /// Send, or Stop while the answer is written.
    fn go(&self, cx: &App) -> gpui_kit::AnyElement {
        let look = Look::of(cx);
        let state = self.hub.state(cx);
        let w = state.words();
        let running = state.target(&self.place).filter(|c| c.is_running()).map(|c| c.id.clone());
        if let Some(id) = running {
            return parts::button(
                "stop",
                w.t("Stop", "Hentikan"),
                parts::Weight::Plain,
                cx,
                self.hub.on(Act::Stop(id)),
            )
            .test_support()
            .border_2()
            .border_color(look.ink)
            .child(Icon::Stop.draw(look.s(12.0), look.ink))
            .into_any_element();
        }
        let read_only = state.target(&self.place).is_some_and(|c| c.read_only);
        let typed = state.draft(&self.place).is_some_and(|d| !d.is_empty());
        let ready = state.blocked().is_none() && !read_only && typed;
        let short = state.short(&self.place).filter(|_| ready);
        // The server decides, so Send stays; but the way on is another one.
        let weight = if short.is_some() || !ready { parts::Weight::Plain } else { parts::Weight::Main };
        let send = parts::button("send", w.t("Send", "Kirim"), weight, cx, self.hub.on(Act::Send(self.place.clone())))
            .font_weight(FontWeight::SEMIBOLD)
            .when(!ready, |d| d.text_color(look.second))
            .test_support()
            .a11y_disabled(!ready);
        let help = short.map(|s| {
            let (words, act) = if s.by_cap {
                (w.t("Change the cap", "Ubah batasnya"), Act::OpenKey(state.spending_key().map(|k| k.id)))
            } else {
                (w.t("Add credit", "Tambah saldo"), Act::AddCredit)
            };
            parts::button("short-of", words, parts::Weight::Main, cx, self.hub.on(act)).test_support()
        });
        div().flex().gap(look.s(8.0)).child(send).children(help).into_any_element()
    }

    /// Where the menus of this field stand.
    fn anchors(&self) -> (&'static str, &'static str) {
        if self.quick { ("quick-model", "quick-preset") } else { ("model", "preset") }
    }

    fn below(&self, tight: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
        let look = Look::of(cx);
        let state = self.hub.state(cx);
        let w = state.words();
        let id = state.model(&self.place);
        let model = match id {
            Some(id) if tight => {
                let name = state.model_name(id);
                name.strip_prefix("Claude ").unwrap_or(name).to_owned()
            }
            Some(id) => state.model_name(id).to_owned(),
            None => w.t("Loading models", "Memuat model").to_owned(),
        };
        let hint = SharedString::from(id.unwrap_or_default().to_owned());
        let preset = state.preset(&self.place).map(|p| p.name.clone());
        let pick = |id: &'static str, anchor: &'static str, name: String, act: Act| {
            parts::press(id, name, cx, self.hub.on(act))
                .relative()
                .flex()
                .items_center()
                .gap(look.s(6.0))
                .h(look.s(32.0))
                .px(look.s(8.0))
                .text_size(look.s(size::NOTE))
                .hover(move |s| s.bg(look.hover))
                .child(parts::anchor(anchor, &self.hub))
        };
        let this = cx.entity();
        let (at_model, at_preset) = self.anchors();
        let has_models = id.is_some();
        let left = div()
            .flex()
            .items_center()
            // In line with the text above.
            .ml(look.s(4.0))
            .child(
                parts::press("attach", w.t("Attach files", "Lampirkan file"), cx, move |_, _, cx| {
                    this.update(cx, |this, cx| this.choose_files(cx));
                })
                .test_support()
                .flex()
                .items_center()
                .h(look.s(32.0))
                .px(look.s(8.0))
                .text_size(look.s(size::NOTE))
                .text_color(look.second)
                .hover(move |s| s.bg(look.hover))
                .child(w.t("Attach", "Lampirkan")),
            )
            .child(if has_models {
                pick(
                    "model",
                    at_model,
                    format!("{} {model}", w.t("Model", "Model")),
                    Act::Show(Overlay::Models(self.place.clone())),
                )
                .font_weight(FontWeight::MEDIUM)
                .tooltip(move |window, cx| parts::hint(hint.clone(), window, cx))
                .child(model)
                .child(Icon::Down.draw(look.s(10.0), look.second))
                .test_support()
                .into_any_element()
            } else {
                div()
                    .px(look.s(8.0))
                    .text_size(look.s(size::NOTE))
                    .text_color(look.second)
                    .child(model)
                    .into_any_element()
            })
            .when(!self.quick && !tight, |d| {
                let words = preset.unwrap_or_else(|| w.t("No preset", "Tanpa preset").to_owned());
                d.child(
                    pick(
                        "preset",
                        at_preset,
                        format!("{} {words}", w.t("Preset", "Preset")),
                        Act::Show(Overlay::Presets(self.place.clone())),
                    )
                    .text_color(look.second)
                    .child(div().max_w(look.s(180.0)).truncate().child(words))
                    .child(Icon::Down.draw(look.s(10.0), look.second))
                    .test_support(),
                )
            });
        // The cost and the button move to a line of their own before anything is cut off.
        div().flex().flex_wrap().items_center().justify_between().gap_y(look.s(8.0)).child(left).child(
            div()
                .flex()
                .flex_1()
                .items_center()
                .justify_end()
                .gap(look.s(if tight { 10.0 } else { 16.0 }))
                .children(self.cost(cx))
                .child(self.go(cx)),
        )
    }

    /// Why nothing can be sent, in the words of the specification.
    fn reason(&self, cx: &App) -> Option<gpui_kit::AnyElement> {
        let look = Look::of(cx);
        let state = self.hub.state(cx);
        let w = state.words();
        let read_only = state.target(&self.place).is_some_and(|c| c.read_only);
        let hub = self.hub.clone();
        if let (Some(Blocked::SignedOut), Some(step)) = (state.blocked(), &state.account.sign_in) {
            return Some(self.signing_in(step, cx).into_any_element());
        }
        let (words, button): (_, Option<(_, parts::Does)>) = match state.blocked() {
            None if read_only => (
                w.t(
                    "This conversation can be read but not continued: another program has it, or a newer one made it.",
                    "Percakapan ini bisa dibaca tetapi tidak bisa dilanjutkan: program lain memakainya, atau versi yang lebih baru membuatnya.",
                ),
                Some((
                    w.t("Go on in a new conversation", "Lanjutkan di percakapan baru"),
                    Box::new(move |cx| hub.act(Act::New, cx)),
                )),
            ),
            None => return None,
            Some(Blocked::SignedOut) if state.account.session == crate::model::Session::Unknown => return None,
            Some(why) => {
                let (words, button) = w.blocked(why, &state.account.session);
                let page = state.account.update.as_ref().map(|u| u.page.clone()).unwrap_or_default();
                let help: parts::Does = Box::new(move |cx| match why {
                    Blocked::NoEngine => hub.0.update(cx, super::store::Store::start_engine),
                    Blocked::TooOld => hub.act(Act::OpenLink(page.clone()), cx),
                    Blocked::SignedOut | Blocked::Offline => hub.act(Act::SignIn { device: false }, cx),
                });
                (words, button.map(|b| (b, help)))
            }
        };
        let banner = banner(words.into(), &look).children(button.map(|(words, help)| {
            parts::button("unblock", words, parts::Weight::Quiet, cx, move |_, _, cx| help(cx))
                .test_support()
                .text_color(look.on_band)
                .border_color(look.on_band)
        }));
        Some(banner.into_any_element())
    }

    /// How far a sign-in is. With conversations on this computer there is no page of its own for it.
    fn signing_in(&self, step: &SignIn, cx: &App) -> impl IntoElement + use<> {
        let look = Look::of(cx);
        let w = self.hub.state(cx).words();
        let browser = ("unblock", w.t("Sign in", "Masuk"), Act::SignIn { device: false });
        let code = ("sign-in-device", w.t("Use a code", "Pakai kode"), Act::SignIn { device: true });
        let cancel = ("cancel-sign-in", w.t("Cancel", "Batal"), Act::CancelSignIn);
        let (words, buttons) = match step {
            SignIn::Browser => (
                w.t(
                    "Your browser is open. Choose there how much this app may spend.",
                    "Browser Anda terbuka. Tentukan di sana berapa yang boleh dipakai aplikasi ini.",
                )
                .to_owned(),
                vec![code, cancel],
            ),
            SignIn::Code { code, page, .. } => (
                w.say(
                    format!("Open {page} on any device and type this code: {code}"),
                    format!("Buka {page} di perangkat mana pun lalu ketik kode ini: {code}"),
                ),
                vec![cancel],
            ),
            SignIn::Failed(why) => (why.clone(), vec![code, browser]),
        };
        banner(words.into(), &look).children(buttons.into_iter().map(|(id, words, act)| {
            parts::button(id, words, parts::Weight::Quiet, cx, self.hub.on(act))
                .test_support()
                .text_color(look.on_band)
                .border_color(look.on_band)
        }))
    }
}

/// The line above the field that says why nothing can be sent.
fn banner(words: SharedString, look: &Look) -> impl ParentElement + IntoElement + use<> {
    div()
        .id("blocked")
        .role(Role::Status)
        .aria_label(words.clone())
        .test_support()
        .flex()
        .items_center()
        .gap(look.s(14.0))
        .px(look.s(14.0))
        .py(look.s(10.0))
        .bg(look.band)
        .text_color(look.on_band)
        .text_size(look.s(size::BODY))
        .line_height(look.s(20.0))
        .child(div().flex_1().min_w_0().child(words))
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let state = self.hub.state(cx);
        let w = state.words();
        let edits = state.draft(&self.place).is_some_and(|d| d.edits.is_some());
        let first = state.target(&self.place).is_none();
        let words = match (self.enter_sends, first) {
            (true, true) => {
                w.t("Ask anything. Shift+Enter makes a new line.", "Tanyakan apa saja. Shift+Enter untuk baris baru.")
            }
            (true, false) => w.t("Go on. Shift+Enter makes a new line.", "Lanjutkan. Shift+Enter untuk baris baru."),
            (false, _) => w.t("Ask anything. Shift+Enter sends.", "Tanyakan apa saja. Shift+Enter mengirim."),
        };
        if self.hint != words {
            self.hint = words;
            self.text.update(cx, |t, cx| t.set_placeholder(words, window, cx));
        }
        // A small window belongs to the answer first: the field starts with one line and never takes more than a share.
        let high = window.viewport_size().height.as_f32() / look.scale;
        let low = high < LOW;
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a small count of lines")]
        let most = ((high * 0.3 / 24.0).floor().clamp(1.0, 10.0)) as usize;
        let least = if low || self.quick { 1 } else { 2 };
        if self.lines != (least, most.max(least)) {
            self.lines = (least, most.max(least));
            self.text.update(cx, |t, cx| t.set_auto_grow(least, most.max(least), cx));
        }
        let tight = low && window.viewport_size().width.as_f32() / look.scale < 640.0;
        let focused = self.text.focus_handle(cx).is_focused(window);
        // The field is wide open for writing nearly all the time, so in a dark window its frame must not shine.
        let calm = look.is_dark() && !focused;
        let (hub, place) = (self.hub.clone(), self.place.clone());
        let (drop_hub, drop_place) = (hub.clone(), place.clone());
        div()
            .id(if self.quick { "quick-composer" } else { "composer" })
            .test_support()
            .flex()
            .flex_col()
            .on_drop(move |paths: &ExternalPaths, _, cx| {
                let paths = paths.paths().to_vec();
                drop_hub.act(Act::AttachPaths { place: drop_place.clone(), paths }, cx);
            })
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(look.hover))
            .children(self.reason(cx))
            .when(edits, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(look.s(14.0))
                        .py(look.s(8.0))
                        .bg(look.code)
                        .text_size(look.s(size::NOTE))
                        .text_color(look.second)
                        .child(w.t(
                            "You are changing an earlier question. Its answers stay beside the new one.",
                            "Anda mengubah pertanyaan sebelumnya. Jawabannya tetap ada di samping yang baru.",
                        ))
                        .child(
                            parts::button(
                                "cancel-edit",
                                w.t("Cancel", "Batal"),
                                parts::Weight::Quiet,
                                cx,
                                self.hub.on(Act::CancelEdit(place.clone())),
                            )
                            .test_support(),
                        ),
                )
            })
            .child(
                div()
                    .when(calm, |d| d.m(px(1.0)).border_1())
                    .when(!calm, |d| d.border_2())
                    .border_color(if focused { look.active } else { look.edge })
                    .bg(look.slab)
                    .px(look.s(12.0))
                    .pt(look.s(11.0))
                    .pb(look.s(9.0))
                    .flex()
                    .flex_col()
                    .gap(look.s(8.0))
                    .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.up(cx)))
                    .children(self.files(cx))
                    .child(
                        Textarea::new(&self.text)
                            .appearance(false)
                            .aria_label(w.t("Message", "Pesan"))
                            .text_size(look.s(size::READ))
                            .line_height(look.s(26.0))
                            .px(px(2.0))
                            .on_paste(move |item, _, cx| paste(item, &hub, &place, cx)),
                    )
                    .child(self.below(tight, cx)),
            )
    }
}

/// Asks the system for files and attaches them to a place.
pub fn choose_files(hub: Hub, place: Place, cx: &mut App) {
    let prompt =
        cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: None });
    cx.spawn(async move |cx| {
        if let Ok(Ok(Some(paths))) = prompt.await {
            cx.update(|cx| hub.act(Act::AttachPaths { place, paths }, cx));
        }
    })
    .detach();
}

/// Pictures and copied files become attachments; text goes on into the field.
fn paste(item: &gpui_kit::ClipboardItem, hub: &Hub, place: &Place, cx: &mut App) -> bool {
    let mut taken = false;
    for entry in item.entries() {
        match entry {
            ClipboardEntry::Image(image) => {
                let kind = image.format.mime_type();
                let end = kind.rsplit('/').next().unwrap_or("png");
                let (name, mime, bytes) = (format!("pasted.{end}"), kind.to_owned(), image.bytes.clone());
                hub.act(Act::AttachBytes { place: place.clone(), name, mime, bytes }, cx);
                taken = true;
            }
            ClipboardEntry::ExternalPaths(paths) => {
                hub.act(Act::AttachPaths { place: place.clone(), paths: paths.paths().to_vec() }, cx);
                taken = true;
            }
            ClipboardEntry::String(_) => {}
        }
    }
    taken
}
