use std::rc::Rc;

use blance_money::{Micros, text};
use blance_tiles::{Account, Day, Floor, LabelRule, Lang, Place, Slot, Spend, Way};
use gpui_kit::{
    Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, div, prelude::FluentBuilder as _, px,
};

use super::look::{DISPLAY_FACE, Look, TITLE_FACE, size};
use super::mark::brand;
use super::parts::{self, Weight};
use super::store::Hub;
use super::tiles;
use crate::model::{Act, SignIn, until};

/// The first start: one button.
pub struct Welcome {
    hub: Hub,
}

impl Welcome {
    /// Shown while nobody is signed in and there is nothing to read.
    pub fn new(hub: Hub, cx: &mut Context<Self>) -> Self {
        cx.observe(&hub.0, |_, _, cx| cx.notify()).detach();
        Self { hub }
    }
}

const ACROSS: u32 = 8;
/// With fewer tiles nobody could read what the picture shows.
const LEAST: u32 = 6;
/// What the words need, with the air at their sides.
const TEXT: f32 = 500.0;

/// A made-up week as the floor of an account, tall like the window.
fn example(rows: u32) -> Floor {
    let today = Day::from_ymd(2026, 12, 23);
    let days: [(i64, [i32; 7]); 3] =
        [(0, [14, 18, 9, 4, 16, 21, 12]), (1, [0, 0, 6, 0, 20, 14, 8]), (3, [3, 5, 0, 2, 4, 0, 6])];
    let spends = days
        .into_iter()
        .flat_map(|(key, amounts)| amounts.into_iter().zip(-6..=0).map(move |(thousand, ago)| (key, thousand, ago)))
        .filter(|(_, thousand, _)| *thousand > 0)
        .map(|(key, thousand, ago)| Spend {
            key,
            slot: Slot(u32::try_from(key).unwrap_or(0)),
            day: today.plus(ago),
            amount: Micros::rupiah(i64::from(thousand) * 1_000),
        })
        .collect();
    let account = Account {
        today,
        from: today.plus(-6),
        spends,
        balance: Micros::rupiah(74_000),
        held: Micros::ZERO,
        pace: None,
    };
    let place = Place {
        way: Way::Rows,
        across: ACROSS,
        max_tiles: ACROSS * rows,
        min_along: rows,
        door: (rows, ACROSS),
        labels: LabelRule::Below { rows: 1.0 },
        lang: Lang::En,
    };
    Floor::lay(&account, &place)
}

impl Render for Welcome {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let state = self.hub.state(cx);
        let w = state.words();
        let all = window.viewport_size();
        let (wide, high) = (all.width.as_f32(), all.height.as_f32());
        let tile = look.s(38.0).as_f32();
        // The words and the button come first. The picture takes what they leave, in whole figures, or stays away.
        let spare = (wide - look.s(TEXT).as_f32()) / tile;
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a count of tiles")]
        let shown = (((spare.max(0.0) as u32) / 2) * 2).min(ACROSS);
        let small = high < look.s(600.0).as_f32() || shown < ACROSS;
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a count of tiles")]
        let rows = (high / tile).ceil().max(4.0) as u32;
        let week = example(rows);
        let about = format!(
            "{} {}.",
            w.t(
                "An example: three keys spent for a week, the gold is what is left. One tile is",
                "Contoh: tiga kunci dipakai selama seminggu, emasnya adalah sisanya. Satu ubin adalah",
            ),
            text::rupiah(week.unit)
        );
        let text = |words: SharedString| {
            div()
                .text_size(look.s(if small { size::BODY } else { size::READ }))
                .line_height(look.s(if small { 22.0 } else { 26.0 }))
                .text_color(look.second)
                .child(words)
        };
        let step = state.account.sign_in.clone();
        let valid = |end| -> SharedString {
            format!("{} {}", w.t("It is valid for another", "Berlaku selama"), until(end, state.now)).into()
        };
        let open = w.t(
            "Your browser is open. Choose there how much this app may spend.",
            "Browser Anda terbuka. Tentukan di sana berapa yang boleh dipakai aplikasi ini.",
        );
        let how = |page: &str| -> SharedString {
            let (open, code) = (
                w.t("Open", "Buka"),
                w.t("on any device and type this code:", "di perangkat mana pun lalu ketik kode ini:"),
            );
            format!("{open} {page} {code}").into()
        };
        let body = match &step {
            None | Some(SignIn::Failed(_)) => div()
                .flex()
                .flex_col()
                .items_start()
                .gap(look.s(if small { 12.0 } else { 18.0 }))
                .when_some(step.as_ref(), |d, step| match step {
                    SignIn::Failed(why) => d.child(
                        div()
                            .id("sign-in-failed")
                            .role(Role::Alert)
                            .aria_label(SharedString::from(why.clone()))
                            .text_color(look.stop)
                            .text_size(look.s(size::BODY))
                            .child(why.clone()),
                    ),
                    _ => d,
                })
                .child(
                    parts::button(
                        "sign-in",
                        w.t("Sign in with your browser", "Masuk lewat browser"),
                        Weight::Main,
                        cx,
                        self.hub.on(Act::SignIn { device: false }),
                    )
                    .test_support()
                    .h(look.s(if small { 40.0 } else { 48.0 }))
                    .px(look.s(24.0))
                    .text_size(look.s(size::READ)),
                )
                .child(
                    parts::button(
                        "sign-in-device",
                        w.t("Sign in on another device", "Masuk di perangkat lain"),
                        Weight::Quiet,
                        cx,
                        self.hub.on(Act::SignIn { device: true }),
                    )
                    .test_support()
                    .text_size(look.s(size::BODY)),
                ),
            Some(SignIn::Browser) => div()
                .flex()
                .flex_col()
                .items_start()
                .gap(look.s(16.0))
                .child(
                    div()
                        .id("waiting")
                        .role(Role::Status)
                        .aria_label(open)
                        .test_support()
                        .text_size(look.s(size::HEAD))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(open),
                )
                .child(
                    parts::button("cancel", w.t("Cancel", "Batal"), Weight::Plain, cx, self.hub.on(Act::CancelSignIn))
                        .test_support(),
                ),
            Some(SignIn::Code { code, page, until: end }) => div()
                .flex()
                .flex_col()
                .items_start()
                .gap(look.s(14.0))
                .child(text(how(page)).id("how").role(Role::Label).aria_label(how(page)))
                .child(
                    parts::code(code.clone(), size::START, cx)
                        .id("code")
                        .role(Role::Status)
                        .aria_label(SharedString::from(code.clone()))
                        .test_support()
                        .line_height(look.s(54.0))
                        .font_weight(FontWeight::SEMIBOLD),
                )
                .child(text(valid(*end)))
                .child(
                    parts::button("cancel", w.t("Cancel", "Batal"), Weight::Plain, cx, self.hub.on(Act::CancelSignIn))
                        .test_support(),
                ),
        };
        div()
            .id("welcome")
            .size_full()
            .flex()
            .bg(look.slab)
            .when(shown >= LEAST, |d| {
                d.child(
                    div()
                        .relative()
                        .flex_none()
                        .h_full()
                        .w(px(tile * shown as f32))
                        .overflow_hidden()
                        .child(tiles::floor(Rc::new(week), px(tile * ACROSS as f32), false, false, cx))
                        // What it shows, so that nobody takes it for an account of their own.
                        .child(
                            div()
                                .absolute()
                                .bottom_0()
                                .w_full()
                                .px(look.s(18.0))
                                .py(look.s(12.0))
                                .bg(look.band)
                                .text_color(look.on_band)
                                .text_size(look.s(size::NOTE))
                                .line_height(look.s(19.0))
                                .child(about),
                        ),
                )
            })
            .child(
                div().id("welcome-text").flex_1().min_w_0().h_full().overflow_y_scroll().child(
                div()
                    .min_h_full()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .px(look.s(if small { 32.0 } else { 64.0 }))
                    .py(look.s(12.0))
                    .gap(look.s(if small { 14.0 } else { 26.0 }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(look.s(12.0))
                            .child(brand(look.s(if small { 26.0 } else { 38.0 }), cx))
                            .child(
                                div()
                                    .text_size(look.s(size::TITLE))
                                    .font_family(TITLE_FACE)
                                    .font_weight(FontWeight::BOLD)
                                    .child("BlanceAI"),
                            ),
                    )
                    .child(
                        div()
                            .text_size(look.s(if small { size::PAGE } else { size::START }))
                            .line_height(look.s(if small { 36.0 } else { 48.0 }))
                            .font_family(DISPLAY_FACE)
                            .font_weight(FontWeight::BOLD)
                            .id("headline")
                            .role(Role::Heading)
                            .aria_level(1)
                            .aria_label(w.t("Every answer shows what it costs.", "Setiap jawaban menunjukkan biayanya."))
                            .child(w.t("Every answer\nshows what it costs.", "Setiap jawaban\nmenunjukkan biayanya.")),
                    )
                    .child(div().max_w(look.s(430.0)).child(text(w.t(
                        "You set a cap for this app when you sign in. It cannot spend more than that.",
                        "Anda menentukan batas untuk aplikasi ini saat masuk. Aplikasi tidak bisa memakai lebih dari itu.",
                    ).into())))
                    .child(body)
                    .child(
                        div().pt(look.s(if small { 0.0 } else { 16.0 })).text_size(look.s(size::NOTE)).text_color(look.second).child(
                            w.t("Your conversations stay on this computer.", "Percakapan Anda tetap di komputer ini."),
                        ),
                    )),
            )
    }
}
