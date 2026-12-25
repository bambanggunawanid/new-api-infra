mod forms;
mod list;

use blance_money::text;
use blance_shapes::CapPeriod;
use gpui_kit::base::FocusTrapElement as _;
use gpui_kit::component::input::{Input, InputEvent, InputState, TextareaState};
use gpui_kit::{
    App, AppContext as _, Bounds, Context, Div, Entity, FocusHandle, Focusable as _, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, Pixels, Render, Role, ScrollHandle, StatefulInteractiveElement as _,
    Styled as _, Subscription, TestSupportExt as _, Window, div, point, prelude::FluentBuilder as _, px, size,
};

use crate::model::{Act, Overlay, Palette, Preset};
use crate::ui::look::{Look, size as type_size};
use crate::ui::parts::{self};
use crate::ui::side;
use crate::ui::store::Hub;
use crate::ui::window::is_narrow;

/// The panel in front of the window: search and commands, choices, and the few forms.
pub struct Panel {
    hub: Hub,
    /// It belongs to the quick window and shows only what was opened there.
    quick: bool,
    overlay: Option<Overlay>,
    /// The first field of whatever is open: words to search, a name.
    first: Entity<InputState>,
    /// Longest answer of a preset, or the cap of a new key.
    number: Entity<InputState>,
    instructions: Entity<TextareaState>,
    /// The line the arrow keys stand on.
    at: usize,
    period: CapPeriod,
    model: Option<String>,
    /// The models of a preset are unfolded to choose from.
    choosing: bool,
    wrong: Option<&'static str>,
    scroll: ScrollHandle,
    /// The most a list may take, found out from its place.
    room: Pixels,
    trap: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Panel {
    /// The one panel of the main window, or of the quick window.
    pub fn new(hub: Hub, quick: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let first = cx.new(|cx| InputState::new(window, cx));
        let number = cx.new(|cx| InputState::new(window, cx));
        let instructions = cx.new(|cx| TextareaState::new(window, cx).auto_grow(4, 10));
        let subscriptions = vec![
            cx.observe_in(&hub.0, window, |this, _, window, cx| this.follow(window, cx)),
            cx.subscribe_in(&first, window, |this, field, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    this.at = 0;
                    this.wrong = None;
                    if this.is_list() {
                        let words = field.read(cx).value().to_string();
                        this.hub.act(Act::Ask(words), cx);
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } if !field.read(cx).is_composing() => this.enter(window, cx),
                _ => {}
            }),
            cx.subscribe_in(&number, window, |this, field, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) && !field.read(cx).is_composing() {
                    this.enter(window, cx);
                }
            }),
        ];
        let mut this = Self {
            hub,
            quick,
            overlay: None,
            first,
            number,
            instructions,
            at: 0,
            period: CapPeriod::Month,
            model: None,
            choosing: false,
            wrong: None,
            scroll: ScrollHandle::new(),
            room: px(430.0),
            trap: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        this.follow(window, cx);
        this
    }

    /// An input method is putting a letter together in one of its fields.
    pub fn is_composing(&self, cx: &App) -> bool {
        self.first.read(cx).is_composing()
            || self.number.read(cx).is_composing()
            || self.instructions.read(cx).is_composing()
    }

    /// A menu beside its button, without a veil. Everything else stands in the middle.
    fn is_menu(&self) -> bool {
        matches!(self.overlay, Some(Overlay::Models(_) | Overlay::Presets(_) | Overlay::Actions(_)))
    }

    fn is_list(&self) -> bool {
        matches!(self.overlay, Some(Overlay::Palette | Overlay::Models(_) | Overlay::Presets(_) | Overlay::Actions(_)))
    }

    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.hub.state(cx);
        let overlay = state.overlay.as_ref().filter(|o| o.in_quick() == self.quick);
        if overlay == self.overlay.as_ref() {
            cx.notify();
            return;
        }
        self.overlay = overlay.cloned();
        self.choosing = false;
        self.at = 0;
        self.wrong = None;
        self.scroll = ScrollHandle::new();
        let w = state.words();
        let hint = match &self.overlay {
            Some(Overlay::Palette) => w.t("Search conversations and commands", "Cari percakapan dan perintah"),
            Some(Overlay::Models(_)) => w.t("Choose a model", "Pilih model"),
            Some(Overlay::Presets(_)) => w.t("Choose a preset", "Pilih preset"),
            Some(Overlay::Actions(_)) => w.t("What to do with this conversation", "Tindakan untuk percakapan ini"),
            _ => "",
        };
        let (mut name, mut number, mut words) = (String::new(), String::new(), String::new());
        match &self.overlay {
            Some(Overlay::Rename(id)) => {
                name = state.conversations.get(id).map(|c| c.title.clone()).unwrap_or_default();
            }
            Some(Overlay::Preset(p)) => {
                name.clone_from(&p.name);
                words.clone_from(&p.instructions);
                self.model.clone_from(&p.model);
                number = p.longest.map(text::count).unwrap_or_default();
            }
            Some(Overlay::NewKey) => {
                number = "50.000".to_owned();
                self.period = CapPeriod::Month;
            }
            // The arrow keys begin on what is chosen now.
            Some(Overlay::Models(_) | Overlay::Presets(_)) => {
                let list = state.palette(false);
                self.at = list.and_then(|l| l.items().position(|i| i.chosen)).unwrap_or(0);
            }
            _ => {}
        }
        if self.overlay.is_some() {
            self.first.update(cx, |f, cx| {
                f.set_placeholder(hint, window, cx);
                f.set_value(name, window, cx);
            });
            self.number.update(cx, |f, cx| f.set_value(number, window, cx));
            self.instructions.update(cx, |f, cx| f.set_value(words, window, cx));
            // A panel without a field has the keyboard itself: Tab leads to its buttons, and Enter does nothing before.
            match &self.overlay {
                Some(
                    Overlay::SignOut
                    | Overlay::DeleteAll
                    | Overlay::MoveHistory
                    | Overlay::Shortcuts
                    | Overlay::Actions(_),
                ) => {
                    self.trap.focus(window, cx);
                }
                _ => self.first.focus_handle(cx).focus(window, cx),
            }
        }
        cx.notify();
    }

    fn palette(&self, cx: &App) -> Option<Palette> {
        self.hub.state(cx).palette(Look::of(cx).is_dark())
    }

    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_list() {
            let act = self.palette(cx).and_then(|p| p.items().nth(self.at).map(|i| i.act.clone()));
            if let Some(act) = act {
                list::run(&self.hub, act, cx);
            }
        } else {
            self.save(window, cx);
        }
    }

    fn save(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let w = self.hub.state(cx).words();
        let name = self.first.read(cx).value().trim().to_owned();
        let number = self.number.read(cx).value().trim().to_owned();
        let act = match self.overlay.clone() {
            Some(Overlay::Rename(conversation)) => Ok(Act::Rename { conversation, title: name }),
            Some(Overlay::Preset(_) | Overlay::NewKey) if name.is_empty() => Err(w.t("Give it a name.", "Beri nama.")),
            Some(Overlay::Preset(old)) => {
                let longest = number.replace('.', "");
                let longest = if longest.is_empty() { Ok(None) } else { longest.parse::<u64>().map(Some) };
                match longest {
                    Ok(longest) if longest.is_none_or(|n| n >= 16) => Ok(Act::SavePreset(Preset {
                        name,
                        model: self.model.clone(),
                        instructions: self.instructions.read(cx).value().trim().to_owned(),
                        longest,
                        ..old
                    })),
                    _ => Err(w.t(
                        "The longest answer is a number of tokens, 16 or more.",
                        "Jawaban terpanjang adalah jumlah token, minimal 16.",
                    )),
                }
            }
            Some(Overlay::NewKey) => match text::parse_rupiah(&number) {
                Ok(cap) => Ok(Act::MakeKey { name, cap, period: self.period }),
                Err(_) => Err(
                    w.t("Write the cap in rupiah, for example 50.000.", "Tulis batas dalam rupiah, misalnya 50.000.")
                ),
            },
            Some(Overlay::SignOut) => Ok(Act::SignOut),
            // Everything is only deleted with the button, never with Enter.
            _ => return,
        };
        match act {
            Ok(act) => self.hub.act(act, cx),
            Err(wrong) => {
                self.wrong = Some(wrong);
                cx.notify();
            }
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_list() {
            return;
        }
        let count = self.palette(cx).map_or(0, |p| p.items().count());
        let last = count.saturating_sub(1);
        self.at = match event.keystroke.key.as_str() {
            "down" => {
                if self.at >= last {
                    0
                } else {
                    self.at + 1
                }
            }
            "up" => {
                if self.at == 0 {
                    last
                } else {
                    self.at - 1
                }
            }
            // No field here that would say it.
            "enter" if matches!(self.overlay, Some(Overlay::Actions(_))) => {
                self.enter(window, cx);
                cx.stop_propagation();
                return;
            }
            "pagedown" => (self.at + 8).min(last),
            "pageup" => self.at.saturating_sub(8),
            _ => return,
        };
        self.scroll.scroll_to_item(self.child_of_scroll(cx));
        cx.stop_propagation();
        cx.notify();
    }

    fn does(&self, act: Act) -> parts::Does {
        let hub = self.hub.clone();
        Box::new(move |cx| hub.act(act.clone(), cx))
    }

    fn body(&self, overlay: &Overlay, cx: &Context<Self>) -> Div {
        let w = self.hub.state(cx).words();
        let look = Look::of(cx);
        let say = |words: &'static str| div().text_size(look.s(type_size::BODY)).line_height(look.s(23.0)).child(words);
        match overlay {
            Overlay::Palette => self.search(w.t("Search conversations and commands", "Cari percakapan dan perintah"), cx),
            Overlay::Models(_) => self.search(w.t("Choose a model", "Pilih model"), cx),
            Overlay::Presets(_) => self.search(w.t("Choose a preset", "Pilih preset"), cx),
            Overlay::Actions(_) => div().child(self.list(cx)),
            Overlay::Rename(_) => self
                .form(w.t("Rename", "Ganti nama"), cx)
                .child(parts::field(cx).child(Input::new(&self.first).appearance(false).aria_label(w.t("Name", "Nama"))))
                .child(self.foot(w.t("Rename", "Ganti nama"), None, cx)),
            Overlay::Shortcuts => self.shortcut_list(cx),
            Overlay::Preset(preset) => self.preset_form(preset, cx),
            Overlay::NewKey => self.key_form(cx),
            Overlay::SignOut => self
                .form(w.t("Sign out", "Keluar"), cx)
                .child(say(w.t(
                    "This app loses its key and can no longer spend. Your conversations stay on this computer.",
                    "Aplikasi ini kehilangan kuncinya dan tidak bisa lagi memakai saldo. Percakapan Anda tetap di komputer ini.",
                )))
                .child(self.foot(w.t("Sign out", "Keluar"), Some(self.does(Act::SignOut)), cx)),
            Overlay::MoveHistory => {
                let hub = self.hub.clone();
                self.form(w.t("Another folder", "Folder lain"), cx)
                    .child(say(w.t(
                        "Choose a folder on this computer. In a folder that is kept in the cloud, two computers writing at the same time can damage a conversation.",
                        "Pilih folder di komputer ini. Di folder yang disimpan di cloud, dua komputer yang menulis bersamaan bisa merusak percakapan.",
                    )))
                    .child(self.foot(
                        w.t("Choose a folder", "Pilih folder"),
                        Some(Box::new(move |cx: &mut App| {
                            hub.act(Act::Close, cx);
                            crate::ui::settings::move_history(&hub, cx);
                        })),
                        cx,
                    ))
            }
            Overlay::DeleteAll => self
                .form(w.t("Delete everything", "Hapus semua"), cx)
                .child(say(w.t(
                    "All conversations and files on this computer are deleted at once, also those of the command line. This cannot be undone.",
                    "Semua percakapan dan file di komputer ini langsung dihapus, juga milik command line. Ini tidak bisa dibatalkan.",
                )))
                .child(self.foot(w.t("Delete everything", "Hapus semua"), Some(self.does(Act::DeleteAll)), cx)),
        }
    }
}

/// Where a menu stands: beside its button, on the side with more room.
struct Spot {
    left: Pixels,
    wide: Pixels,
    /// From the top of the window, or from its foot when the menu grows upwards.
    top: Result<Pixels, Pixels>,
    room: Pixels,
}

impl Panel {
    fn spot(&self, look: &Look, window: &Window, cx: &App) -> Spot {
        let store = self.hub.0.read(cx);
        let all = window.viewport_size();
        let (name, wide) = match (&self.overlay, self.quick) {
            (Some(Overlay::Models(_)), false) => ("model", 420.0),
            (Some(Overlay::Models(_)), true) => ("quick-model", 420.0),
            (Some(Overlay::Presets(_)), false) => ("preset", 420.0),
            (Some(Overlay::Presets(_)), true) => ("quick-preset", 420.0),
            _ => ("more", 280.0),
        };
        let pointer = store.pointer.filter(|_| name == "more").map(|p| Bounds::new(p, size(px(0.0), px(0.0))));
        // Without a button in sight, for example when the menu was asked for on another page, it stands near the foot.
        let button = pointer
            .or_else(|| store.anchors.get(name).copied())
            .unwrap_or_else(|| Bounds::new(point(all.width / 3.0, all.height - look.s(60.0)), size(px(0.0), px(0.0))));
        const GAP: Pixels = px(6.0);
        let edge = px(10.0);
        let wide = look.s(wide).min(all.width - edge * 2.0);
        // The three dots stand at the right edge: their menu ends where they end.
        let left = if name == "more" && pointer.is_none() { button.right() - wide } else { button.left() };
        let left = left.clamp(edge, (all.width - wide - edge).max(edge));
        let (above, below) = (button.top() - GAP - edge, all.height - button.bottom() - GAP - edge);
        if above > below {
            Spot { left, wide, top: Err(all.height - button.top() + GAP), room: above }
        } else {
            Spot { left, wide, top: Ok(button.bottom() + GAP), room: below }
        }
    }
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let Some(overlay) = self.overlay.clone() else { return div().into_any_element() };
        let wide = match overlay {
            Overlay::Shortcuts => 860.0,
            Overlay::Preset(_) => 660.0,
            Overlay::Rename(_) | Overlay::NewKey | Overlay::SignOut | Overlay::DeleteAll | Overlay::MoveHistory => {
                520.0
            }
            _ => 680.0,
        };
        let all = window.viewport_size();
        let hub = self.hub.clone();
        let menu = self.is_menu();
        // The head of a list takes some of the room.
        let spot = menu.then(|| self.spot(&look, window, cx));
        self.room = spot.as_ref().map_or(look.s(430.0), |s| {
            let head = if matches!(overlay, Overlay::Actions(_)) { px(4.0) } else { look.s(86.0) };
            (s.room - head).clamp(look.s(72.0), look.s(400.0))
        });
        // The middle of the page and not of the window, or it would cover the edge of the left column.
        let beside = if self.quick || is_narrow(window) { px(0.0) } else { look.s(side::WIDTH) };
        let has_foot = matches!(overlay, Overlay::Preset(_));
        let panel = div()
            .id("panel")
            .role(if menu { Role::Menu } else { Role::Dialog })
            .aria_label(name(&overlay, self.hub.state(cx).words()))
            .test_support()
            .key_context("Panel")
            .occlude()
            .bg(look.slab)
            .border_2()
            .border_color(look.ink)
            .capture_key_down(cx.listener(|this, event, window, cx| this.key(event, window, cx)))
            .on_mouse_down_out(move |_, _, cx| hub.act(Act::Close, cx))
            // Tab goes round inside the panel and never to what lies behind it.
            .child(
                div()
                    .when(has_foot, |d| d.flex().flex_col().max_h(all.height * 0.86))
                    .child(self.body(&overlay, cx))
                    .focus_trap("panel-body", &self.trap),
            );
        let veil = div().id("veil").absolute().inset_0().occlude();
        match spot {
            Some(spot) => veil
                .child(panel.absolute().left(spot.left).w(spot.wide).map(|d| match spot.top {
                    Ok(top) => d.top(top),
                    Err(foot) => d.bottom(foot),
                }))
                .into_any_element(),
            None => veil
                .bg(gpui_kit::black().opacity(if look.is_dark() { 0.5 } else { 0.28 }))
                .flex()
                .justify_center()
                .items_start()
                .pl(beside)
                .pt((all.height * 0.06).max(px(12.0)))
                .child(
                    panel
                        .w(look.s(wide))
                        .max_w(all.width - beside - px(32.0))
                        .max_h(all.height * 0.9)
                        .when(!has_foot, gpui_kit::StatefulInteractiveElement::overflow_y_scroll),
                )
                .into_any_element(),
        }
    }
}

fn name(overlay: &Overlay, w: crate::model::Words) -> &'static str {
    match overlay {
        Overlay::Palette => w.t("Search", "Cari"),
        Overlay::Models(_) => w.t("Models", "Model"),
        Overlay::Presets(_) | Overlay::Preset(_) => w.t("Preset", "Preset"),
        Overlay::Actions(_) => w.t("Conversation", "Percakapan"),
        Overlay::Rename(_) => w.t("Rename", "Ganti nama"),
        Overlay::Shortcuts => w.t("Keyboard shortcuts", "Pintasan papan ketik"),
        Overlay::NewKey => w.t("New key", "Kunci baru"),
        Overlay::SignOut => w.t("Sign out", "Keluar"),
        Overlay::MoveHistory => w.t("Another folder", "Folder lain"),
        Overlay::DeleteAll => w.t("Delete everything", "Hapus semua"),
    }
}
