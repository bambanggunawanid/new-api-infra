//! The large picture at the top of Home: the floor of tiles, the days over it, and the balance on its gold.

use std::rc::Rc;

use blance_money::{Micros, text};
use blance_tiles::{Fill, Floor, HeroLayout, Label, LabelRule, Place, Rect, Space, Steps, Way, When, tile_count, unit};
use gpui_kit::{
    App, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, TextRun, Window, div,
    prelude::FluentBuilder as _, px, relative,
};

use super::Home;
use crate::model::{Act, Drawn};
use crate::ui::icons::Icon;
use crate::ui::look::{DISPLAY_FACE, Look, TITLE_FACE, size};
use crate::ui::parts::{self, Weight};
use crate::ui::tiles;

impl Home {
    /// The floor for a width: with the balance on the gold when some height allows it, and never more than `high`.
    pub(super) fn lay(
        drawn: &Drawn,
        (width, high): (f32, f32),
        em: f64,
        look: &Look,
        lang: blance_tiles::Lang,
    ) -> Floor {
        let page = f64::from(width / look.scale);
        // The largest number wins; among equals the lowest floor, which leaves more of the page.
        let size = |f: &Floor| match stand(em, f.gold_space(page), page) {
            HeroLayout::OnGold(size) => size,
            _ => 0,
        };
        [12, 10, 8]
            .into_iter()
            .map(|rows| Self::lay_in(rows, drawn, width, look, lang))
            .filter(|floor| width / floor.along as f32 * floor.across as f32 <= high)
            .map(|floor| (size(&floor), floor))
            .max_by_key(|(size, _)| *size)
            .filter(|(size, _)| *size > 0)
            .map_or_else(|| Self::lay_in(8, drawn, width, look, lang), |(_, floor)| floor)
    }

    /// Few enough tiles that a figure stays large. The floor grows with the window and never gets fine.
    pub(super) fn lay_in(rows: u32, drawn: &Drawn, width: f32, look: &Look, lang: blance_tiles::Lang) -> Floor {
        const LEAST: f32 = 29.0;
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a count of tiles")]
        let most = ((width / LEAST).floor().clamp(18.0, 60.0) as u32) / 2 * 2;
        // As long as the money, and two courses more for the door. So the gold is as wide as it can be.
        let total = drawn.account.total();
        let tiles = tile_count(total, unit(total, rows * (most - 2), Steps::Coarse));
        let along = (tiles.div_ceil(rows * 2) * 2 + 2).clamp(most / 2, most);
        let tile = f64::from(width) / f64::from(along);
        let letter = f64::from(look.scale) * 7.4 / tile;
        Floor::lay(
            &drawn.account,
            &Place {
                way: Way::Columns,
                across: rows,
                max_tiles: rows * (most - 2),
                min_along: along,
                door: (2, 4),
                labels: LabelRule::Beside { letter, air: 18.0 / tile },
                lang,
            },
        )
    }

    pub(super) fn band(labels: &[Label], cx: &App) -> impl IntoElement + use<> {
        let look = Look::of(cx);
        let part = |at: f64| {
            #[expect(clippy::cast_possible_truncation, reason = "a part of a line on the screen")]
            relative(at as f32)
        };
        div().relative().w_full().h(look.s(38.0)).bg(look.band).text_color(look.on_band).children(
            labels.iter().enumerate().map(|(n, label)| {
                let today = label.when == When::Today;
                div()
                    .absolute()
                    .top_0()
                    .h_full()
                    .left(part(label.start))
                    .w(part(label.end - label.start))
                    .flex()
                    .items_center()
                    .px(look.s(8.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(look.s(size::NOTE))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(today, |d| d.bg(look.slab).text_color(look.ink))
                    .when(label.when == When::Future, |d| d.text_color(look.gold))
                    .when(!today && n > 0, |d| d.border_l_1().border_color(look.on_band.opacity(0.25)))
                    .child(SharedString::from(label.text.clone()))
            }),
        )
    }

    /// What is said about the balance: what happens now, how long it lasts, and what of it is free.
    pub(super) fn sentences(&self, floor: &Floor, cx: &App) -> Sentences {
        let state = self.hub.state(cx);
        let w = state.words();
        let balance = state.account.balance.unwrap_or_default();
        let running = u64::from(balance.running_requests);
        let now = match running {
            0 => w.t("Nothing is running now.", "Tidak ada yang berjalan sekarang.").to_owned(),
            n => format!(
                "{} {} {}.",
                w.t("Working.", "Bekerja."),
                text::plural(n, w.t("request", "permintaan"), w.t("requests", "permintaan")),
                w.t("running", "berjalan")
            ),
        };
        let free = balance.held_idr_micro.is_positive().then(|| {
            format!(
                "{} {} {} {} {}.",
                text::rupiah(balance.free_idr_micro),
                w.t("is free.", "bebas."),
                text::rupiah(balance.held_idr_micro),
                w.t("is held by", "ditahan oleh"),
                text::plural(
                    running,
                    w.t("running request", "permintaan yang berjalan"),
                    w.t("running requests", "permintaan yang berjalan")
                )
            )
        });
        Sentences { now, lasts: format!("{} {}", w.t("left.", "tersisa."), floor.forecast.sentence(w.0)), free }
    }

    /// Balance, forecast and status: on the gold when it is wide enough, else on the wall above the floor.
    pub(super) fn hero(&self, floor: Floor, width: f32, em: f64, cx: &App) -> impl IntoElement + use<> {
        let look = Look::of(cx);
        let store = self.hub.0.read(cx);
        let state = &store.state;
        let w = state.words();
        let balance = state.account.balance.map_or(Micros::ZERO, |b| b.balance_idr_micro);
        let page = f64::from(width) / f64::from(look.scale);
        let layout = stand(em, floor.gold_space(page), page);
        let said = self.sentences(&floor, cx);
        let label =
            format!("{} {} {}", text::rupiah(balance), said.lasts, said.free.as_deref().unwrap_or(said.now.as_str()));
        let tile = width / floor.along.max(1) as f32;
        // The same four lines wherever they stand, in the order of the website.
        let words = |size: u32, on_gold: bool| {
            #[expect(clippy::cast_precision_loss, reason = "a size of type")]
            let size = size as f32;
            let small = size < 88.0 && on_gold;
            div()
                .flex()
                .flex_col()
                .text_color(if on_gold { look.on_gold } else { look.ink })
                .text_size(look.s(size::BODY))
                .line_height(look.s(20.0))
                .child(said.now.clone())
                .child(
                    div()
                        .pt(look.s(6.0))
                        .text_size(look.s(size))
                        .line_height(look.s(size * 0.98))
                        .font_family(DISPLAY_FACE)
                        .font_weight(FontWeight::BOLD)
                        .whitespace_nowrap()
                        // The first letter has air on its left that the lines above and below do not have.
                        .ml(look.s(-size * 0.045))
                        .child(text::no_break(&text::rupiah(balance))),
                )
                .child(
                    div()
                        .pt(look.s(6.0))
                        .text_size(look.s(if small { size::HEAD } else { size::TITLE }))
                        .line_height(look.s(if small { 24.0 } else { 29.0 }))
                        .font_family(TITLE_FACE)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(day_together(&said.lasts)),
                )
                .children(said.free.clone().map(|free| div().pt(look.s(8.0)).child(free)))
        };
        let on_gold = match (layout, floor.plain_gold()) {
            (HeroLayout::OnGold(size), Some(r)) => Some((size, r)),
            _ => None,
        };
        let above = match layout {
            HeroLayout::Above(size) if on_gold.is_none() => Some(size),
            _ => None,
        };
        // The door has room for its words, or it is a plus and the words stand beside the number.
        let longest = look.s(if w.0 == blance_tiles::Lang::En { DOOR.0 } else { DOOR.1 }).as_f32();
        let roomy = floor.door.is_some_and(|r| r.w as f32 * tile >= longest);
        let door = floor.door.map(|r| self.door(r, tile, roomy, cx));
        let band = Self::band(&floor.labels, cx);
        div()
            .id("hero")
            .role(Role::Region)
            .aria_label(SharedString::from(label))
            .test_support()
            .flex()
            .flex_col()
            .children(above.map(|size| {
                div()
                    .px(look.s(32.0))
                    .pt(look.s(22.0))
                    .pb(look.s(22.0))
                    .flex()
                    .items_end()
                    .gap(look.s(20.0))
                    .child(words(size, false).flex_1().min_w_0())
                    .when(!roomy, |d| {
                        d.child(parts::button(
                            "add-credit",
                            w.t("Add credit", "Tambah saldo"),
                            Weight::Plain,
                            cx,
                            self.hub.on(Act::AddCredit),
                        ))
                    })
            }))
            .child(band)
            .child(
                div()
                    .relative()
                    .child(tiles::floor(Rc::new(floor), px(width), true, store.blink, cx))
                    .children(on_gold.map(|(size, r)| {
                        place(r, tile).flex().flex_col().justify_center().px(look.s(24.0)).child(words(size, true))
                    }))
                    .children(door),
            )
    }

    /// The bare end of the floor is the way to more credit.
    pub(super) fn door(&self, r: Rect, tile: f32, roomy: bool, cx: &App) -> impl IntoElement + use<> {
        let look = Look::of(cx);
        let words = self.hub.state(cx).words().t("Add credit", "Tambah saldo");
        let lines = words.split(' ').map(|word| div().whitespace_nowrap().child(SharedString::from(word)));
        place(r, tile).child(
            parts::press("add-credit-door", words, cx, self.hub.on(Act::AddCredit))
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .bg(look.band)
                .text_color(look.on_band)
                .text_size(look.s(size::NOTE))
                .line_height(look.s(17.0))
                .font_weight(FontWeight::SEMIBOLD)
                .hover(|s| s.opacity(0.92))
                .tooltip(move |window, cx| parts::hint(words.into(), window, cx))
                .child(
                    div()
                        .when(roomy, |d| d.pb(look.s(6.0)))
                        .child(Icon::Plus.draw(look.s(if roomy { 20.0 } else { 24.0 }), look.gold)),
                )
                .when(roomy, |d| d.children(lines))
                .test_support(),
        )
    }

    /// The first Home of a new customer: a bare floor, and three amounts that could lie on it.
    pub(super) fn nothing_yet(&self, width: f32, cx: &App) -> impl IntoElement + use<> {
        const ROWS: u32 = 8;
        /// The amount, its tiles across, and where it begins. One tile is always the same amount.
        const AMOUNTS: [(i64, u32, u32); 3] = [(50_000, 2, 1), (100_000, 4, 7), (250_000, 10, 13)];
        const HIGH: u32 = 4;
        let look = Look::of(cx);
        let state = self.hub.state(cx);
        let w = state.words();
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a count of tiles")]
        let columns = ((width / look.s(33.0).as_f32()).round().clamp(6.0, 80.0) as u32).next_multiple_of(2);
        let tile = width / columns as f32;
        let answer = self.usual_answer(cx);
        let fields = AMOUNTS.into_iter().enumerate().filter(|(_, (_, wide, from))| from + wide.max(&5) < columns).map(
            |(n, (rupiah, wide, from))| {
                let amount = Micros::rupiah(rupiah);
                let about = answer.as_ref().map(|(cost, _)| {
                    let count = u64::try_from(amount.get() / cost.get().max(1)).unwrap_or(0);
                    // Two digits are all that such a guess is worth.
                    let round = if count >= 100 { count / 10 * 10 } else { count };
                    format!(
                        "{} {}",
                        w.t("about", "sekitar"),
                        text::plural(round, w.t("answer", "jawaban"), w.t("answers", "jawaban"))
                    )
                });
                let name = format!("{} {}", w.t("Add", "Tambah"), text::rupiah(amount));
                place(Rect { x: from, y: 1, w: wide.max(5), h: 6 }, tile).child(
                    parts::press(("amount", n), name, cx, self.hub.on(Act::AddCredit))
                        .size_full()
                        .flex()
                        .flex_col()
                        .hover(|s| s.opacity(0.85))
                        .child(tiles::field(Fill::Loose, wide, HIGH, px(tile), cx))
                        .child(
                            div()
                                .flex_1()
                                .bg(look.slab)
                                .pt(look.s(6.0))
                                .line_height(look.s(19.0))
                                .child(
                                    div()
                                        .text_size(look.s(size::HEAD))
                                        .font_family(TITLE_FACE)
                                        .font_weight(FontWeight::BOLD)
                                        .child(text::rupiah(amount)),
                                )
                                .child(
                                    div()
                                        .text_size(look.s(size::NOTE))
                                        .text_color(look.second)
                                        .whitespace_nowrap()
                                        .children(about),
                                ),
                        )
                        .test_support(),
                )
            },
        );
        let fields: Vec<_> = fields.collect();
        let note = answer.map(|(cost, model)| {
            format!(
                "{} {model}: {} {}.",
                w.t("Counted with", "Dihitung dengan"),
                w.t("2.500 tokens in and 1.000 out cost", "2.500 token masuk dan 1.000 keluar berharga"),
                text::rupiah(cost)
            )
        });
        let sentence = w.t(
            "Nothing is laid yet. The credit you add becomes tiles.",
            "Belum ada ubin. Saldo yang Anda tambah menjadi ubin.",
        );
        div()
            .id("hero")
            .role(Role::Region)
            .aria_label(SharedString::from(format!("Rp 0. {sentence}")))
            .test_support()
            .flex()
            .flex_col()
            .child(
                div()
                    .px(look.s(32.0))
                    .pt(look.s(22.0))
                    .pb(look.s(20.0))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(look.s(24.0))
                    .gap_y(look.s(6.0))
                    .child(
                        div()
                            .text_size(look.s(EMPTY))
                            .line_height(look.s(EMPTY))
                            .font_family(DISPLAY_FACE)
                            .font_weight(FontWeight::BOLD)
                            .whitespace_nowrap()
                            .child(text::no_break(&text::rupiah(Micros::ZERO))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(look.s(280.0))
                            .max_w(look.s(400.0))
                            .text_size(look.s(size::TITLE))
                            .line_height(look.s(29.0))
                            .font_family(TITLE_FACE)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(sentence),
                    )
                    .child(
                        parts::button(
                            "add-credit",
                            w.t("Add credit", "Tambah saldo"),
                            Weight::Main,
                            cx,
                            self.hub.on(Act::AddCredit),
                        )
                        .ml_auto(),
                    ),
            )
            .child(
                div()
                    .relative()
                    .border_t_2()
                    .border_b_2()
                    .border_color(look.ink)
                    .child(tiles::field(Fill::Empty, columns, ROWS, px(tile), cx))
                    .children(fields),
            )
            .child(
                div()
                    .px(look.s(32.0))
                    .pt(look.s(12.0))
                    .text_size(look.s(size::NOTE))
                    .text_color(look.second)
                    .children(note),
            )
    }

    /// What one usual answer costs with the model that is set, and the name of the model. The website counts the same way.
    fn usual_answer(&self, cx: &App) -> Option<(Micros, String)> {
        let state = self.hub.state(cx);
        let model = state.model(&crate::model::Place::New).and_then(|id| state.account.model(id))?;
        let price = model.price;
        let cost = Micros::of_tokens(2_500, price.input_idr_per_mtok)
            .saturating_add(Micros::of_tokens(1_000, price.output_idr_per_mtok));
        cost.is_positive().then(|| (cost, model.name.clone()))
    }
}

/// What the longest word on the door needs with its air: "credit", and "Tambah".
const DOOR: (f32, f32) = (54.0, 64.0);

/// The size of a balance of nothing.
const EMPTY: f32 = 72.0;

/// `Wednesday 30 December.` never breaks in the middle.
fn day_together(sentence: &str) -> String {
    let mut parts: Vec<&str> = sentence.rsplitn(3, ' ').collect();
    parts.reverse();
    match parts[..] {
        [before, date, month] if date.bytes().all(|b| b.is_ascii_digit()) => {
            format!("{before}\u{a0}{date}\u{a0}{month}")
        }
        _ => sentence.to_owned(),
    }
}

/// The words beside the balance.
pub(super) struct Sentences {
    now: String,
    lasts: String,
    /// Only while something is held.
    free: Option<String>,
}

/// The width of an amount at a type size of 1, as this window really sets it.
pub(super) fn em_of(amount: &str, window: &Window) -> f64 {
    const SIZE: f32 = 100.0;
    let font = gpui_kit::Font { weight: FontWeight::BOLD, ..gpui_kit::font(DISPLAY_FACE) };
    let run = TextRun {
        len: text::no_break(amount).len(),
        font,
        color: gpui_kit::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window.text_system().shape_line(text::no_break(amount).into(), px(SIZE), &[run], None);
    f64::from(line.width.as_f32() / SIZE)
}

/// Where the balance stands and how large, by the rules of the design: on the plain gold when a large number and the
/// lines around it fit there, else above the floor.
fn stand(em: f64, gold: Option<Space>, page: f64) -> HeroLayout {
    const SIZES: [u32; 7] = [128, 112, 96, 88, 80, 72, 64];
    const AIR: f64 = 24.0;
    /// The status, two lines of forecast, two of what is free, and the gaps between them. A smaller number has smaller
    /// lines around it.
    const LINES: (f64, f64) = (140.0, 128.0);
    const SENTENCE: f64 = 300.0;
    let fits = |size: u32, width: f64, height: f64| f64::from(size) * em <= width && f64::from(size) <= height;
    let lines = |size: u32| if size < 88 { LINES.1 } else { LINES.0 };
    if let Some(gold) = gold.filter(|g| g.width >= SENTENCE + 2.0 * AIR)
        && let Some(size) = SIZES.into_iter().find(|s| fits(*s, gold.width - 2.0 * AIR, gold.height - lines(*s) - AIR))
    {
        return HeroLayout::OnGold(size);
    }
    HeroLayout::Above((24..=80).rev().find(|s| fits(*s, page - 64.0, f64::MAX)).unwrap_or(24))
}

/// An absolute place on the floor.
fn place(r: Rect, tile: f32) -> gpui_kit::Div {
    let at = |n: u32| -> Pixels { px(n as f32 * tile) };
    div().absolute().left(at(r.x)).top(at(r.y)).w(at(r.w)).h(at(r.h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_balance_stands_on_the_gold_only_when_all_of_it_fits() {
        let gold = |width, height| Some(Space { width, height });
        // Rp 202.268 is about 4.8 times as wide as high in the tight face.
        assert_eq!(stand(4.8, gold(760.0, 400.0), 1_400.0), HeroLayout::OnGold(128));
        assert_eq!(stand(4.8, gold(614.0, 346.0), 1_400.0), HeroLayout::OnGold(112));
        assert_eq!(stand(4.8, gold(400.0, 268.0), 916.0), HeroLayout::OnGold(72), "the size the app opens with");
        assert_eq!(stand(4.8, gold(340.0, 262.0), 916.0), HeroLayout::Above(80), "too narrow");
        assert_eq!(stand(4.8, gold(760.0, 200.0), 916.0), HeroLayout::Above(80), "too low");
        assert_eq!(stand(4.8, None, 300.0), HeroLayout::Above(49), "nothing left, small window");
    }
}
