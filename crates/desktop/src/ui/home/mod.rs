mod hero;

use blance_money::{Micros, text};
use blance_shapes::{KeyState, RequestState};
use blance_tiles::{Fill, Floor, Slot, request as request_strip};
use gpui_kit::{
    AnyElement, App, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, div,
    prelude::FluentBuilder as _,
};

use hero::em_of;

use crate::model::{Act, Drawn, clock, day_of, draw};
use crate::ui::look::{Look, TITLE_FACE, size};
use crate::ui::parts::{self, Weight};
use crate::ui::store::Hub;
use crate::ui::tiles;

/// Home: the floor of tiles, how long it lasts, what needs the customer, and the last requests.
pub struct Home {
    hub: Hub,
    table: bool,
}

impl Home {
    /// The first page of the account.
    pub fn new(hub: Hub, cx: &mut Context<Self>) -> Self {
        cx.observe(&hub.0, |_, _, cx| cx.notify()).detach();
        Self { hub, table: false }
    }

    fn legend(&self, floor: &Floor, drawn: &Drawn, width: f32, cx: &App) -> impl IntoElement + use<> {
        let look = Look::of(cx);
        let state = self.hub.state(cx);
        let w = state.words();
        let entries: Vec<AnyElement> = floor
            .legend
            .iter()
            .filter(|share| share.fill != Fill::Gold)
            .map(|share| {
                let key = share.key.and_then(|k| drawn.id(k)).and_then(|id| state.account.key(id));
                let name = match (share.fill, share.key.and_then(|k| drawn.name(k))) {
                    (Fill::Held, _) => w.t("held for now", "ditahan sementara").to_owned(),
                    (_, Some(name)) => name.to_owned(),
                    _ => text::plural(
                        u64::from(share.keys),
                        w.t("other key", "kunci lain"),
                        w.t("other keys", "kunci lain"),
                    ),
                };
                let note = match (share.fill, key) {
                    (Fill::Held, _) => format!(
                        "{} {}",
                        w.t("by", "oleh"),
                        text::plural(
                            u64::from(state.account.balance.map_or(0, |b| b.running_requests)),
                            w.t("request", "permintaan"),
                            w.t("requests", "permintaan")
                        )
                    ),
                    (_, Some(key)) if state.account.own_key == Some(key.id) => {
                        w.t("this app", "aplikasi ini").to_owned()
                    }
                    (_, Some(key)) if key.state != KeyState::Working => w.key_state(key.state).to_lowercase(),
                    _ => String::new(),
                };
                div()
                    .flex()
                    .gap(look.s(12.0))
                    .child(tiles::icon(share.fill, look.s(44.0), cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .text_size(look.s(size::NOTE))
                            .line_height(look.s(17.0))
                            .child(div().truncate().child(parts::middle(&name, 26)))
                            .child(
                                div()
                                    .text_size(look.s(size::HEAD))
                                    .line_height(look.s(23.0))
                                    .font_family(TITLE_FACE)
                                    .font_weight(FontWeight::BOLD)
                                    .whitespace_nowrap()
                                    .child(text::rupiah(share.amount)),
                            )
                            .child(div().text_size(look.s(size::SMALL)).text_color(look.second).child(note)),
                    )
                    .into_any_element()
            })
            .collect();
        // Equal columns, so that the amounts of two rows stand below each other.
        let columns = match width / look.scale {
            1_100.0.. => 6,
            620.0.. => 3,
            _ => 2,
        };
        div().grid().grid_cols(columns).gap_x(look.s(20.0)).gap_y(look.s(20.0)).children(entries)
    }

    /// The same numbers in words, for whoever cannot or does not want to read a picture.
    fn as_table(&self, drawn: &Drawn, cx: &App) -> impl IntoElement + use<> {
        let look = Look::of(cx);
        let w = self.hub.state(cx).words();
        let rows: Vec<AnyElement> = drawn
            .account
            .table()
            .into_iter()
            .rev()
            .map(|row| {
                let day = row.day.map_or_else(|| w.t("Before", "Sebelumnya").to_owned(), |d| d.long(w.0));
                let parts: Vec<String> = row
                    .parts
                    .iter()
                    .map(|(key, amount)| {
                        format!("{} {}", drawn.name(*key).unwrap_or(w.t("others", "lainnya")), text::rupiah(*amount))
                    })
                    .collect();
                div()
                    .flex()
                    .gap(look.s(20.0))
                    .py(look.s(9.0))
                    .border_b_1()
                    .border_color(look.rule)
                    .text_size(look.s(size::BODY))
                    .child(div().w(look.s(190.0)).flex_none().child(day))
                    .child(div().flex_1().text_color(look.second).child(parts.join(", ")))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(text::rupiah(row.total)))
                    .into_any_element()
            })
            .collect();
        div()
            .id("floor-table")
            .role(Role::Table)
            .aria_label(w.t("Spending by day", "Pemakaian per hari"))
            .test_support()
            .children(rows)
    }

    /// Keys that have stopped or soon will, with the way out beside them.
    fn needs_you(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let look = Look::of(cx);
        let state = self.hub.state(cx);
        let w = state.words();
        let mut keys: Vec<_> = state
            .account
            .keys
            .iter()
            .filter(|k| matches!(k.state, KeyState::AtCap | KeyState::NearCap | KeyState::Blocked | KeyState::Expired))
            .collect();
        keys.sort_by_key(|k| (k.state != KeyState::AtCap, k.left_idr_micro));
        if keys.is_empty() {
            return None;
        }
        let rows: Vec<AnyElement> = keys
            .into_iter()
            .take(4)
            .enumerate()
            .map(|(n, key)| {
                let cap = text::rupiah(key.cap_idr_micro);
                let (does, note) = match key.state {
                    KeyState::NearCap => (
                        w.t("is near its cap", "mendekati batasnya"),
                        format!("{} {} {cap}.", text::rupiah(key.left_idr_micro), w.t("left of", "tersisa dari")),
                    ),
                    KeyState::Blocked => (
                        w.t("was stopped by us", "dihentikan oleh kami"),
                        w.t(
                            "Its cap is not the reason. Write to us and we tell you why.",
                            "Bukan karena batasnya. Hubungi kami untuk mengetahui alasannya.",
                        )
                        .to_owned(),
                    ),
                    KeyState::Expired => (
                        w.t("has expired", "sudah kedaluwarsa"),
                        w.t("Its last day is over. Make a new key.", "Hari terakhirnya sudah lewat. Buat kunci baru.")
                            .to_owned(),
                    ),
                    _ => (
                        w.t("has stopped", "berhenti"),
                        format!("{} {cap}.", w.t("It spent its cap of", "Batasnya habis,")),
                    ),
                };
                let title = format!("{} {does}", key.name);
                // More cap helps only where the cap is in the way.
                let by_cap = matches!(key.state, KeyState::AtCap | KeyState::NearCap);
                let words =
                    if by_cap { w.t("Change cap", "Ubah batas") } else { w.t("Show the key", "Lihat kuncinya") };
                div()
                    .flex()
                    .gap(look.s(14.0))
                    .py(look.s(14.0))
                    .border_b_1()
                    .border_color(look.rule)
                    .child(tiles::icon(Fill::Key(Slot(key.tile)), look.s(38.0), cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_size(look.s(size::BODY)).font_weight(FontWeight::SEMIBOLD).child(title))
                            .child(div().text_size(look.s(size::NOTE)).text_color(look.second).child(note)),
                    )
                    .child(
                        parts::button(("raise", n), words, Weight::Plain, cx, self.hub.on(Act::OpenKey(Some(key.id))))
                            .aria_label(SharedString::from(format!("{words} {}", key.name)))
                            .test_support(),
                    )
                    .into_any_element()
            })
            .collect();
        Some(div().flex().flex_col().child(parts::section(w.t("Needs you", "Perlu Anda"), cx)).children(rows))
    }

    fn requests(&self, cx: &App) -> impl IntoElement + use<> {
        let look = Look::of(cx);
        let store = self.hub.0.read(cx);
        let state = &store.state;
        let w = state.words();
        let rows = &state.account.requests;
        let largest = rows.iter().map(|r| r.cost_idr_micro).max().unwrap_or(Micros::ZERO);
        let lines: Vec<AnyElement> = rows
            .iter()
            .take(9)
            .enumerate()
            .map(|(n, r)| {
                let tile = state.account.key(r.key_id).map_or(0, |k| k.tile);
                let fill = Fill::Key(Slot(tile));
                let runs = r.state == RequestState::Running;
                let free = r.state == RequestState::Failed || r.state == RequestState::Lost;
                let middle = if runs {
                    w.t("writing now", "sedang menulis").to_owned()
                } else if free {
                    why(r.error_code.as_deref(), w)
                } else {
                    format!(
                        "{} {}, {} {}, {}",
                        text::count(r.input_tokens),
                        w.t("in", "masuk"),
                        text::count(r.output_tokens),
                        w.t("out", "keluar"),
                        text::seconds(r.total_ms.unwrap_or(0))
                    )
                };
                div()
                    .id(("request", n))
                    .role(Role::ListItem)
                    .aria_label(SharedString::from(format!(
                        "{}, {}, {middle}, {}",
                        r.key_name,
                        r.model,
                        text::rupiah(r.cost_idr_micro)
                    )))
                    .test_support()
                    .flex()
                    .items_center()
                    .gap(look.s(14.0))
                    .py(look.s(9.0))
                    .border_b_1()
                    .border_color(look.rule)
                    .child(
                        parts::code(clock(r.at, &state.account.zone), size::NOTE, cx)
                            .w(look.s(44.0))
                            .flex_none()
                            .text_color(look.second),
                    )
                    .child(tiles::icon(fill, look.s(26.0), cx))
                    .child(
                        div()
                            .w(look.s(170.0))
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(look.s(size::BODY))
                                    .line_height(look.s(19.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(SharedString::from(r.key_name.clone())),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(look.s(size::SMALL))
                                    .text_color(look.second)
                                    .child(SharedString::from(state.model_name(&r.model).to_owned())),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(look.s(size::NOTE))
                            .text_color(if free { look.stop } else { look.second })
                            .child(middle),
                    )
                    .child(div().w(look.s(5.5) * 32.0).flex_none().flex().justify_end().child(tiles::strip(
                        request_strip(
                            if runs { r.held_idr_micro } else { r.cost_idr_micro },
                            if runs { Micros::ZERO } else { r.cost_idr_micro },
                            !runs,
                            fill,
                            largest,
                        ),
                        look.s(5.5),
                        runs && store.blink,
                        cx,
                    )))
                    .child(
                        div()
                            .w(look.s(78.0))
                            .flex_none()
                            .text_right()
                            .text_size(look.s(size::BODY))
                            .font_weight(FontWeight::BOLD)
                            .child(text::rupiah(r.cost_idr_micro)),
                    )
                    .into_any_element()
            })
            .collect();
        let none = lines.is_empty();
        div()
            .id("requests")
            .role(Role::List)
            .aria_label(w.t("Last requests", "Permintaan terakhir"))
            .flex()
            .flex_col()
            .child(parts::section(w.t("Last requests", "Permintaan terakhir"), cx))
            .children(lines)
            .when(none, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .py(look.s(14.0))
                        .text_size(look.s(size::BODY))
                        .text_color(look.second)
                        .child(
                            w.t(
                                "Your first question will appear here.",
                                "Pertanyaan pertama Anda akan muncul di sini.",
                            ),
                        )
                        .child(
                            parts::button(
                                "first-question",
                                w.t("New conversation", "Percakapan baru"),
                                Weight::Plain,
                                cx,
                                self.hub.on(Act::New),
                            )
                            .test_support(),
                        ),
                )
            })
    }
}

fn why(code: Option<&str>, w: crate::model::Words) -> String {
    match code {
        Some("api_key_spend_limit_exceeded") => w.t("refused: cap reached", "ditolak: batas tercapai"),
        Some("credit_balance_exhausted") => w.t("refused: not enough credit", "ditolak: saldo kurang"),
        _ => w.t("failed, not charged", "gagal, tidak ada biaya"),
    }
    .to_owned()
}

impl Render for Home {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let width = crate::ui::window::pane_width(window, &look);
        let state = self.hub.state(cx);
        let w = state.words();
        let page = div().id("home").size_full().overflow_y_scroll().flex().flex_col();
        let (Some(floor), true) = (state.account.floor.as_ref(), state.account.balance.is_some()) else {
            return page.child(
                div()
                    .p(look.s(32.0))
                    .text_color(look.second)
                    .child(w.t("Asking for your balance\u{2026}", "Meminta saldo Anda\u{2026}")),
            );
        };
        let drawn = draw(floor, &state.account.zone);
        if drawn.account.total().is_zero() {
            return page
                .child(self.nothing_yet(width, cx))
                .child(div().px(look.s(32.0)).pt(look.s(34.0)).pb(look.s(40.0)).child(self.requests(cx)));
        }
        let em = em_of(&text::rupiah(drawn.account.balance), window);
        let laid = Self::lay(&drawn, (width, window.viewport_size().height.as_f32() * 0.45), em, &look, w.0);
        let since = day_of(floor.start, &state.account.zone);
        let spent: Micros = drawn.account.spends.iter().map(|s| s.amount).fold(Micros::ZERO, Micros::saturating_add);
        let facts = format!(
            "{} {} {}: {} {}. {} {}.",
            w.t("Since", "Sejak"),
            since.short(w.0).split(' ').next().unwrap_or_default(),
            since.date(w.0),
            text::rupiah(spent),
            w.t("spent", "dipakai"),
            w.t("One tile is", "Satu ubin adalah"),
            text::rupiah(laid.unit)
        );
        let (legend, table) = (self.legend(&laid, &drawn, width, cx), self.table);
        page.child(self.hero(laid, width, em, cx)).child(
            div()
                .flex()
                .flex_col()
                .gap(look.s(30.0))
                .px(look.s(32.0))
                .pt(look.s(14.0))
                .pb(look.s(40.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(look.s(size::NOTE))
                        .text_color(look.second)
                        .child(facts)
                        .child(
                            parts::button(
                                "as-table",
                                if table {
                                    w.t("Show as tiles", "Tampilkan sebagai ubin")
                                } else {
                                    w.t("Show as table", "Tampilkan sebagai tabel")
                                },
                                Weight::Quiet,
                                cx,
                                cx.listener(|this, _, _, cx| {
                                    this.table = !this.table;
                                    cx.notify();
                                }),
                            )
                            .test_support(),
                        ),
                )
                .when(!table, |d| d.child(legend))
                .when(table, |d| d.child(self.as_table(&drawn, cx)))
                .children(self.needs_you(cx))
                .child(self.requests(cx)),
        )
    }
}
