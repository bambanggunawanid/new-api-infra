use std::collections::HashMap;

use blance_common::{Id, Key as KeyRef};
use blance_money::{Micros, text};
use blance_shapes::{Key, KeyState};
use blance_tiles::{Cap, Fill, Scale, Slot, Tick};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Role, SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _,
    Window, div, prelude::FluentBuilder as _, px, relative,
};

use super::look::{Look, size};
use super::parts::{self, Weight};
use super::store::Hub;
use super::tiles;
use crate::model::{Act, Overlay, moment};

/// Keys: every cap on one scale, sorted by what needs the customer.
pub struct Keys {
    hub: Hub,
    /// The field for a new cap, one for each row that was opened.
    caps: HashMap<Id<KeyRef>, Entity<InputState>>,
    /// Why the typed cap was not taken.
    wrong: Option<String>,
}

const NAME: f32 = 206.0;
const LEFT: f32 = 128.0;
const BUTTON: f32 = 92.0;

/// How the rows stand in the width there is.
#[derive(Clone, Copy)]
struct Lay {
    /// The strip has a line of its own below the name, because beside it only a few tiles would fit.
    stacked: bool,
    tile: f32,
    along: u32,
}

impl Lay {
    fn new(width: f32, look: &Look) -> Self {
        let all = width - look.s(64.0).as_f32();
        let beside = all - look.s(NAME + LEFT + BUTTON + 14.0).as_f32();
        let stacked = beside < 260.0 * look.scale;
        let room = if stacked { all - 14.0 } else { beside };
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a count of tiles")]
        let along = ((room / 11.5).floor().max(12.0) as u32) / 2 * 2;
        Self { stacked, tile: (room / along as f32).min(16.0), along }
    }
}

impl Keys {
    /// The page with all keys.
    pub fn new(hub: Hub, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_in(&hub.0, window, |this, _, window, cx| this.follow(window, cx)).detach();
        let mut this = Self { hub, caps: HashMap::new(), wrong: None };
        this.follow(window, cx);
        this
    }

    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.hub.state(cx);
        let open = state.key_form.open.and_then(|id| state.account.key(id)).cloned();
        self.caps.retain(|id, _| open.as_ref().is_some_and(|k| k.id == *id));
        if let Some(key) = open.filter(|k| !self.caps.contains_key(&k.id)) {
            self.wrong = None;
            let now = text::count(u64::try_from(key.cap_idr_micro.whole_rupiah()).unwrap_or(0));
            let field = cx.new(|cx| InputState::new(window, cx).default_value(now));
            let id = key.id;
            cx.subscribe(&field, move |this: &mut Self, _, event: &InputEvent, cx| match event {
                InputEvent::PressEnter { .. } => this.save(id, cx),
                InputEvent::Change => {
                    this.wrong = None;
                    cx.notify();
                }
                _ => {}
            })
            .detach();
            self.caps.insert(id, field);
        }
        cx.notify();
    }

    /// An input method is putting a letter together in the field for a cap.
    pub fn is_composing(&self, cx: &App) -> bool {
        self.caps.values().any(|f| f.read(cx).is_composing())
    }

    fn typed(&self, id: Id<KeyRef>, cx: &App) -> Option<Result<Micros, text::ParseAmountError>> {
        self.caps.get(&id).map(|f| text::parse_rupiah(&f.read(cx).value()))
    }

    fn save(&mut self, id: Id<KeyRef>, cx: &mut Context<Self>) {
        let w = self.hub.state(cx).words();
        match self.typed(id, cx) {
            Some(Ok(cap)) => self.hub.act(Act::SetCap { key: id, cap }, cx),
            Some(Err(_)) => {
                self.wrong = Some(
                    w.t(
                        "Write an amount in rupiah, for example 75.000.",
                        "Tulis jumlah dalam rupiah, misalnya 75.000.",
                    )
                    .to_owned(),
                );
                cx.notify();
            }
            None => {}
        }
    }

    fn axis(
        ticks: &[Tick],
        lay: Lay,
        wide: f32,
        w: crate::model::Words,
        unit: Micros,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let look = Look::of(cx);
        div()
            .flex()
            .when(lay.stacked, |d| d.flex_col().gap(look.s(8.0)))
            .when(!lay.stacked, |d| d.items_end())
            .pb(look.s(6.0))
            .border_b_2()
            .border_color(look.ink)
            .text_size(look.s(size::SMALL))
            .text_color(look.second)
            .child(div().w(look.s(NAME)).flex_none().child(format!(
                "{} {}",
                w.t("One tile is", "Satu ubin adalah"),
                text::rupiah(unit)
            )))
            .child(div().relative().w(px(wide)).h(look.s(18.0)).children(ticks.iter().map(|t| {
                #[expect(clippy::cast_possible_truncation, reason = "a part of a line on the screen")]
                let at = t.at as f32;
                div()
                    .absolute()
                    .left(relative(at))
                    .h_full()
                    .pl(look.s(5.0))
                    .border_l_1()
                    .border_color(look.edge)
                    .whitespace_nowrap()
                    .child(if t.amount.is_zero() {
                        "Rp 0".to_owned()
                    } else {
                        text::rupiah(t.amount).trim_start_matches("Rp ").to_owned()
                    })
            })))
    }

    fn row(&self, n: usize, key: &Key, scale: &Scale, lay: Lay, cx: &Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let store = self.hub.0.read(cx);
        let state = &store.state;
        let w = state.words();
        let own = state.account.own_key == Some(key.id);
        let spends = state.spending_key().map(|k| k.id) == Some(key.id);
        let open = state.key_form.open == Some(key.id);
        let waiting = state.key_form.waiting.contains(&key.id);
        let fill = Fill::Key(Slot(key.tile));
        let stopped = matches!(key.state, KeyState::AtCap | KeyState::Expired | KeyState::Blocked);
        let strip =
            scale.cap(&Cap { cap: key.cap_idr_micro, spent: key.spent_idr_micro, held: key.held_idr_micro }, fill);
        #[expect(clippy::cast_possible_truncation, reason = "a length on the screen")]
        let post = strip.end() as f32 * lay.tile * strip.along as f32;
        let note = match key.last_used_at {
            None => w.t("Waiting for its first request", "Menunggu permintaan pertama").to_owned(),
            Some(at) => {
                format!("{} {}", w.t("Last used", "Terakhir dipakai"), moment(at, state.now, &state.account.zone, w.0))
            }
        };
        let tile = lay.tile;
        let paused = key.state == KeyState::Paused;
        let full = SharedString::from(key.name.clone());
        let toggle = Act::Pause { key: key.id, paused: !paused };
        let money = |beside: bool| {
            div()
                .flex_1()
                .relative()
                .h(px(tile * 4.0 + 8.0))
                .flex()
                .items_center()
                .child(tiles::strip(strip.clone(), px(tile), store.blink, cx))
                // The cap is a post at the end of the strip: a wall the money cannot pass.
                .child(div().absolute().top_0().left(px(post + 2.0)).w(px(4.0)).h_full().bg(if stopped {
                    look.stop
                } else {
                    look.ink
                }))
                .when(!open && beside, |d| {
                    d.child(
                        div()
                            .absolute()
                            .left(px(post + 18.0))
                            .max_w(look.s(170.0))
                            .text_size(look.s(size::SMALL))
                            .line_height(look.s(17.0))
                            .text_color(look.second)
                            .child(note.clone()),
                    )
                })
        };
        div()
            .id(("key", n))
            .role(Role::ListItem)
            .aria_label(SharedString::from(format!(
                "{}, {}, {} {}",
                key.name,
                w.key_state(key.state),
                text::rupiah(key.left_idr_micro),
                w.t("left", "tersisa")
            )))
            .test_support()
            .flex()
            .flex_col()
            // The line stands on the edges of the head; only the ground of an open row reaches out.
            .relative()
            .border_b_1()
            .border_color(look.rule)
            .when(open, |d| {
                d.child(div().absolute().top_0().bottom_0().left(look.s(-16.0)).right(look.s(-16.0)).bg(look.code))
            })
            .child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .py(look.s(14.0))
                    .child(
                        div()
                            .when(lay.stacked, |d| d.flex_1().min_w_0())
                            .when(!lay.stacked, |d| d.w(look.s(NAME)).flex_none())
                            .flex()
                            .gap(look.s(12.0))
                            .child(tiles::icon(fill, look.s(42.0), cx))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .pr(look.s(10.0))
                                    .child(
                                        div()
                                            .id(("key-name", n))
                                            .truncate()
                                            .text_size(look.s(size::BODY))
                                            .line_height(look.s(20.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .tooltip(move |window, cx| parts::hint(full.clone(), window, cx))
                                            .child(parts::middle(&key.name, if lay.stacked { 40 } else { 18 })),
                                    )
                                    .child(
                                        div()
                                            .text_size(look.s(size::SMALL))
                                            .line_height(look.s(18.0))
                                            .text_color(if stopped { look.stop } else { look.second })
                                            .child(if own {
                                                format!(
                                                    "{}, {}",
                                                    w.key_state(key.state),
                                                    w.t("this app", "aplikasi ini")
                                                )
                                            } else {
                                                w.key_state(key.state).to_owned()
                                            }),
                                    )
                                    .child(
                                        parts::code(
                                            format!(
                                                "{}\u{2026}{}",
                                                key.prefix.trim_start_matches("sk-blc-"),
                                                key.last4
                                            ),
                                            12.5,
                                            cx,
                                        )
                                        .text_color(look.second),
                                    ),
                            ),
                    )
                    .children((!lay.stacked).then(|| money(true)))
                    .child(
                        div()
                            .w(look.s(LEFT))
                            .flex_none()
                            .text_right()
                            .child(
                                div()
                                    .text_size(look.s(size::READ))
                                    .line_height(look.s(21.0))
                                    .font_weight(FontWeight::BOLD)
                                    .child(text::rupiah(key.left_idr_micro)),
                            )
                            .child(
                                div().text_size(look.s(size::SMALL)).text_color(look.second).whitespace_nowrap().child(
                                    format!(
                                        "{} {}",
                                        w.t("left of", "dari"),
                                        text::rupiah(key.cap_idr_micro).trim_start_matches("Rp ")
                                    ),
                                ),
                            )
                            .child(
                                div()
                                    .text_size(look.s(size::SMALL))
                                    .text_color(look.second)
                                    .child(w.period(key.cap_period).to_lowercase()),
                            ),
                    )
                    .child(
                        div().w(look.s(BUTTON)).flex_none().flex().justify_end().child(
                            parts::button(
                                ("open-key", n),
                                if open { w.t("Close", "Tutup") } else { w.t("Change", "Ubah") },
                                Weight::Plain,
                                cx,
                                self.hub.on(Act::OpenKey((!open).then_some(key.id))),
                            )
                            .aria_label(SharedString::from(format!(
                                "{} {}",
                                if open { w.t("Close", "Tutup") } else { w.t("Change", "Ubah") },
                                key.name
                            )))
                            .aria_expanded(open)
                            .when(waiting, |d| d.opacity(0.5))
                            .test_support(),
                        ),
                    ),
            )
            .when(lay.stacked, |d| d.child(div().relative().flex().pb(look.s(14.0)).child(money(false))))
            .when(open, |d| d.child(self.form(key, lay, spends, paused, toggle, cx)))
            .into_any_element()
    }

    /// What can be changed about one key.
    fn form(
        &self,
        key: &Key,
        lay: Lay,
        spends: bool,
        paused: bool,
        toggle: Act,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let look = Look::of(cx);
        let state = self.hub.state(cx);
        let w = state.words();
        let id = key.id;
        let usable = state.account.usable.contains(&id);
        let field = self.caps.get(&id);
        let typed = self.typed(id, cx).and_then(Result::ok);
        let words = match typed {
            Some(cap) => format!("{} {}", w.t("Set the cap to", "Jadikan batasnya"), text::rupiah(cap)),
            None => w.t("Set the cap", "Tetapkan batas").to_owned(),
        };
        let steps = [25_000, 50_000, 100_000].map(|more| key.cap_idr_micro.saturating_add(Micros::rupiah(more)));
        let less = typed.is_some_and(|cap| cap <= key.spent_idr_micro);
        div()
            .relative()
            .flex()
            .flex_wrap()
            .gap_x(look.s(40.0))
            .gap_y(look.s(18.0))
            .when(!lay.stacked, |d| d.pl(look.s(NAME)))
            .pb(look.s(20.0))
            .pt(look.s(2.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(look.s(10.0))
                    .child(
                        div()
                            .text_size(look.s(size::BODY))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(w.t("Its cap", "Batasnya")),
                    )
                    .child(div().flex().gap(look.s(8.0)).children(steps.into_iter().enumerate().map(|(n, cap)| {
                        let shown = text::rupiah_signed(cap - key.cap_idr_micro).replace("Rp ", "");
                        let field = field.cloned();
                        parts::choice(("step", n), shown, typed == Some(cap), cx, move |_, window, cx| {
                            if let Some(field) = &field {
                                let words = text::rupiah(cap).trim_start_matches("Rp ").to_owned();
                                field.update(cx, |f, cx| f.set_value(words, window, cx));
                            }
                        })
                    })))
                    .children(field.map(|field| {
                        div()
                            .flex()
                            .gap(look.s(8.0))
                            .child(
                                parts::field(cx)
                                    .w(look.s(150.0))
                                    .child(div().text_color(look.second).child("Rp"))
                                    .child(
                                        Input::new(field)
                                            .appearance(false)
                                            .aria_label(w.t("New cap in rupiah", "Batas baru dalam rupiah")),
                                    ),
                            )
                            .child(
                                parts::button(
                                    "save-cap",
                                    words,
                                    Weight::Main,
                                    cx,
                                    cx.listener(move |this, _, _, cx| this.save(id, cx)),
                                )
                                .test_support(),
                            )
                    }))
                    .child(
                        div().max_w(look.s(420.0)).text_size(look.s(size::SMALL)).text_color(look.second).child(
                            match (&self.wrong, less) {
                                (Some(wrong), _) => wrong.clone(),
                                (None, true) => w
                                    .t(
                                        "That is less than it has spent, so it stops at once.",
                                        "Itu kurang dari yang sudah dipakai, jadi langsung berhenti.",
                                    )
                                    .to_owned(),
                                _ => w
                                    .t(
                                        "Requests are refused when the cap is reached, whatever a program does.",
                                        "Permintaan ditolak saat batas tercapai, apa pun yang dilakukan program.",
                                    )
                                    .to_owned(),
                            },
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(look.s(10.0))
                    .child(
                        div()
                            .text_size(look.s(size::BODY))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(w.t("Requests", "Permintaan")),
                    )
                    .child(
                        parts::switch(
                            "allowed",
                            format!("{}: {}", key.name, w.t("requests allowed", "permintaan diizinkan")),
                            !paused,
                            (w.t("Allowed", "Diizinkan"), w.t("Paused", "Dijeda")),
                            cx,
                            self.hub.on(toggle),
                        )
                        .test_support()
                        .w(look.s(110.0)),
                    )
                    .when(usable && !spends, |d| {
                        d.child(
                            parts::button(
                                "use-key",
                                w.t("Use it in this app", "Pakai di aplikasi ini"),
                                Weight::Plain,
                                cx,
                                self.hub.on(Act::UseKey(id)),
                            )
                            .test_support(),
                        )
                    })
                    .when(spends, |d| {
                        d.child(
                            div()
                                .text_size(look.s(size::SMALL))
                                .text_color(look.second)
                                .child(w.t("This app spends with this key.", "Aplikasi ini memakai kunci ini.")),
                        )
                    }),
            )
    }
}

/// Stopped keys first, then those near their cap, then the rest by what they spent.
fn rank(key: &Key) -> (u8, std::cmp::Reverse<Micros>) {
    let first = match key.state {
        KeyState::Blocked | KeyState::AtCap | KeyState::Expired => 0,
        KeyState::NearCap => 1,
        KeyState::Working => 2,
        KeyState::Unused => 3,
        KeyState::Paused => 4,
    };
    (first, std::cmp::Reverse(key.spent_idr_micro))
}

impl Render for Keys {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let state = self.hub.state(cx);
        let w = state.words();
        let width = super::window::pane_width(window, &look);
        let mut keys: Vec<Key> = state.account.keys.clone();
        keys.sort_by_key(rank);
        let balance = state.account.balance.unwrap_or_default();
        // The strips take what the names and amounts leave; tiles stay large enough to know a pattern.
        let lay = Lay::new(width, &look);
        let (tile, along) = (lay.tile, lay.along);
        let amounts: Vec<Micros> = keys.iter().map(|k| k.cap_idr_micro).chain([balance.balance_idr_micro]).collect();
        let scale = Scale::new(&amounts, 4, along);
        let count = |states: &[KeyState]| keys.iter().filter(|k| states.contains(&k.state)).count() as u64;
        let (stopped, near) =
            (count(&[KeyState::AtCap, KeyState::Expired, KeyState::Blocked]), count(&[KeyState::NearCap]));
        let mut facts = Vec::new();
        if stopped > 0 {
            facts.push(format!("{stopped} {}", w.t("stopped", "berhenti")));
        }
        if near > 0 {
            facts.push(format!("{near} {}", w.t("near its cap", "mendekati batas")));
        }
        let rest = if facts.is_empty() { String::new() } else { format!("{}.", facts.join(", ")) };
        let first = format!("{}.", text::plural(keys.len() as u64, w.t("key", "kunci"), w.t("keys", "kunci")));
        let blink = self.hub.0.read(cx).blink;
        let credit = tiles::strip(scale.credit(balance.balance_idr_micro, balance.held_idr_micro), px(tile), blink, cx);
        let (beside, below) = if lay.stacked { (None, Some(credit)) } else { (Some(credit), None) };
        let rows: Vec<AnyElement> = keys.iter().enumerate().map(|(n, key)| self.row(n, key, &scale, lay, cx)).collect();
        div().id("keys").size_full().overflow_y_scroll().child(
            div()
                .flex()
                .flex_col()
                .px(look.s(32.0))
                .pt(look.s(30.0))
                .pb(look.s(40.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .pb(look.s(26.0))
                        .child(parts::page_title(first, rest, cx).test_support())
                        .child(
                            parts::button(
                                "new-key",
                                w.t("New key", "Kunci baru"),
                                Weight::Plain,
                                cx,
                                self.hub.on(Act::Show(Overlay::NewKey)),
                            )
                            .test_support(),
                        ),
                )
                .child(Self::axis(&scale.ticks, lay, tile * along as f32, w, scale.unit, cx))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .when(lay.stacked, |d| d.flex_wrap().gap_y(look.s(12.0)))
                        .py(look.s(14.0))
                        .border_b_2()
                        .border_color(look.ink)
                        .child(
                            div()
                                .when(lay.stacked, |d| d.flex_1().min_w_0())
                                .when(!lay.stacked, |d| d.w(look.s(NAME)).flex_none())
                                .flex()
                                .gap(look.s(12.0))
                                .child(tiles::icon(Fill::Gold, look.s(42.0), cx))
                                .child(
                                    div()
                                        .child(
                                            div()
                                                .text_size(look.s(size::BODY))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child(w.t("Your credit", "Saldo Anda")),
                                        )
                                        .child(
                                            div()
                                                .text_size(look.s(size::SMALL))
                                                .text_color(look.second)
                                                .child(w.t("shared by all keys", "dipakai semua kunci")),
                                        ),
                                ),
                        )
                        .children(beside.map(|strip| div().flex_1().child(strip)))
                        .child(
                            div()
                                .w(look.s(LEFT))
                                .flex_none()
                                .text_right()
                                .child(
                                    div()
                                        .text_size(look.s(size::READ))
                                        .font_weight(FontWeight::BOLD)
                                        .child(text::rupiah(balance.balance_idr_micro)),
                                )
                                .child(
                                    div()
                                        .text_size(look.s(size::SMALL))
                                        .text_color(look.second)
                                        .child(w.t("left in the account", "tersisa di akun")),
                                ),
                        )
                        .child(
                            div().w(look.s(BUTTON)).flex_none().flex().justify_end().child(
                                parts::button(
                                    "add-credit",
                                    w.t("Add", "Tambah"),
                                    Weight::Plain,
                                    cx,
                                    self.hub.on(Act::AddCredit),
                                )
                                .test_support(),
                            ),
                        )
                        .children(below.map(|strip| div().w_full().child(strip))),
                )
                .child(
                    div()
                        .id("key-list")
                        .role(Role::List)
                        .aria_label(w.t("Keys", "Kunci"))
                        .flex()
                        .flex_col()
                        .children(rows),
                ),
        )
    }
}
