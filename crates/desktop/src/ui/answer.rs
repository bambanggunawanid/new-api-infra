use blance_money::text;
use blance_tiles::{Fill, Slot, Strip};
use gpui_kit::{
    App, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, div, prelude::FluentBuilder as _, px,
};

use super::look::{Look, size};
use super::parts::{self, Weight};
use super::store::Hub;
use super::{question::branches, tiles};
use crate::model::{Act, Answer, Conversation, End, Failure, Message, Overlay, Phase, Place, Refusal, State};

/// Where an answer ends.
#[derive(Clone, Copy)]
pub struct At {
    /// The number of the message in its conversation.
    pub number: usize,
    /// There is room for everything in one line.
    pub wide: bool,
}

/// The end of an answer: what is wrong with it if anything is, and what it cost.
pub fn end(at: At, c: &Conversation, m: &Message, a: &Answer, hub: &Hub, cx: &App) -> impl IntoElement + use<> {
    let look = Look::of(cx);
    let index = at.number;
    let refused = matches!(a.end(), Some(End::Refused(_) | End::Failed(_)));
    let ending = hub.state(cx).words().ending(a);
    div()
        .flex()
        .flex_col()
        .pb(look.s(6.0))
        .children(ending.map(|words| {
            div().when(!a.text().is_empty(), |d| d.mt(look.s(14.0))).child(trouble(index, c, m, a, words, hub, cx))
        }))
        .when(!refused, |d| d.child(receipt(at, c, m, a, hub, cx)))
        .when(refused && c.place(m).1 > 1, |d| d.child(div().pt(look.s(8.0)).child(branches(index, c, m, hub, cx))))
}

/// A tile of the strip in a receipt. Sixteen of them are its longest.
const TILE: f32 = 7.0;

/// The line under an answer: a strip of tiles for the money, the cost, the tokens, the time.
fn receipt(at: At, c: &Conversation, m: &Message, a: &Answer, hub: &Hub, cx: &App) -> impl IntoElement + use<> {
    let look = Look::of(cx);
    let index = at.number;
    let store = hub.0.read(cx);
    let state = &store.state;
    let w = state.words();
    let line = div()
        .mt(look.s(16.0))
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(look.s(14.0))
        .gap_y(look.s(6.0))
        .min_h(look.s(22.0))
        .text_size(look.s(size::NOTE))
        .line_height(look.s(20.0))
        .text_color(look.second);
    let fill = Fill::Key(Slot(state.pattern));
    let largest = State::largest_hold(c);
    let tile = look.s(TILE);
    // The words stay where they are while the strip becomes shorter.
    let place = |strip: Strip, held: Strip| {
        div().flex_none().w(tile * held.along as f32).child(tiles::strip(strip, tile, store.blink, cx))
    };
    if a.is_running() {
        let held = a.held.unwrap_or_default();
        let used = a.so_far.unwrap_or_default().min(held);
        let words = match a.phase {
            Phase::Asked => w.t("Asking", "Meminta"),
            Phase::Waiting => w.t("Waiting for the first word", "Menunggu kata pertama"),
            Phase::Stopping => w.t("Stopping", "Menghentikan"),
            Phase::Writing | Phase::Ended(_) => w.t("Writing", "Menulis"),
        };
        return line
            .id(("running", index))
            .role(Role::Status)
            .aria_label(words)
            .test_support()
            .when(held.is_positive(), |d| {
                let strip = tiles::money(used, held, 0, fill, largest);
                d.child(place(strip.clone(), strip))
            })
            .child(div().text_color(look.ink).font_weight(FontWeight::SEMIBOLD).child(words))
            .when(held.is_positive(), |d| {
                d.child(match a.so_far {
                    Some(so_far) => format!(
                        "{} {}, {} {} {}",
                        text::rupiah(so_far),
                        w.t("so far", "sejauh ini"),
                        w.t("up to", "sampai"),
                        text::rupiah(held),
                        w.t("held", "ditahan")
                    ),
                    None => format!("{} {} {}", w.t("up to", "sampai"), text::rupiah(held), w.t("held", "ditahan")),
                })
            })
            .into_any_element();
    }
    let cost_name = |cost| SharedString::from(format!("{} {}", w.t("Cost", "Biaya"), text::rupiah(cost)));
    if let Some(s) = store.settling.get(&m.id) {
        let now = tiles::money(s.cost, s.held, s.lifted, fill, largest.max(s.held));
        let words = format!(
            "{} {} {} {}, {}",
            text::rupiah(s.cost),
            w.t("of", "dari"),
            text::rupiah(s.held),
            w.t("used", "dipakai"),
            w.t("the rest came back", "sisanya kembali")
        );
        return line
            .child(place(now, tiles::money(s.cost, s.held, 0, fill, largest.max(s.held))))
            .child(
                div()
                    .id(("answer-cost", index))
                    .role(Role::Status)
                    .aria_label(cost_name(s.cost))
                    .test_support()
                    .text_color(look.ink)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(words),
            )
            .child(actions(index, c, m, hub, cx))
            .into_any_element();
    }
    let versions = c.place(m).1 > 1;
    // With several versions side by side it matters who wrote this one, and then there is no room for the seconds.
    let author = (a.model != c.model || versions).then(|| short_name(state.model_name(&a.model)).to_owned());
    let numbers = a.receipt.as_ref().filter(|r| r.cost.is_some()).map(|r| {
        let hint = format!("{}, {}, {}", a.model, text::seconds(r.millis), r.request);
        let hint = SharedString::from(hint);
        div()
            .id(("numbers", index))
            .flex()
            .gap(look.s(14.0))
            .tooltip(move |window, cx| parts::hint(hint.clone(), window, cx))
            .child(format!(
                "{} {}, {} {}",
                text::count(r.input),
                w.t("in", "masuk"),
                text::count(r.output),
                w.t("out", "keluar")
            ))
            .child(author.unwrap_or_else(|| text::seconds(r.millis)))
            .test_support()
    });
    let stopped = (a.end() == Some(&End::Stopped)).then(|| w.t("Stopped by you", "Dihentikan oleh Anda"));
    let money = a.cost().map(|cost| {
        div()
            .flex()
            .items_center()
            .gap(look.s(14.0))
            .child(
                div()
                    .id(("answer-cost", index))
                    .role(Role::Status)
                    .aria_label(cost_name(cost))
                    .test_support()
                    .text_size(look.s(size::BODY))
                    .text_color(look.ink)
                    .font_weight(FontWeight::BOLD)
                    .child(text::rupiah(cost)),
            )
            .child(tiles::strip(tiles::money(cost, cost, 0, fill, largest), tile, false, cx))
    });
    let actions = actions(index, c, m, hub, cx);
    if at.wide {
        line.children(money).children(numbers).children(stopped).child(actions).into_any_element()
    } else {
        // The numbers go to a line of their own, never the buttons.
        line.children(money)
            .child(actions)
            .child(div().w_full().flex().flex_wrap().gap_x(look.s(14.0)).children(numbers).children(stopped))
            .into_any_element()
    }
}

/// `Sonnet 5.6`: the name of a model without the family that all its brothers share.
fn short_name(name: &str) -> &str {
    name.strip_prefix("Claude ").unwrap_or(name)
}

/// What can be done with an answer. Together, so that a narrow line never leaves one of them alone.
fn actions(index: usize, c: &Conversation, m: &Message, hub: &Hub, cx: &App) -> Div {
    let look = Look::of(cx);
    let state = hub.state(cx);
    let w = state.words();
    let (conversation, message) = (c.id.clone(), m.id.clone());
    let again = !c.is_running() && !c.read_only;
    div()
        .flex()
        .flex_none()
        .items_center()
        .ml_auto()
        .gap(look.s(14.0))
        .child(branches(index, c, m, hub, cx))
        .child(
            parts::button(
                ("copy", index),
                w.t("Copy", "Salin"),
                Weight::Quiet,
                cx,
                hub.on(Act::CopyMessage { conversation: conversation.clone(), message: message.clone() }),
            )
            .aria_label(w.t("Copy this answer", "Salin jawaban ini"))
            .test_support(),
        )
        .when(again, |d| {
            let act = Act::Retry { conversation, answer: message };
            let button = parts::button(("retry", index), w.t("Retry", "Ulangi"), Weight::Quiet, cx, hub.on(act));
            d.child(parts::usable(button, why_not(state)))
        })
}

/// Why nothing can be asked at this moment, for the hint of a button that is off.
fn why_not(state: &State) -> Option<&'static str> {
    state.blocked().map(|why| state.words().blocked(why, &state.account.session).0)
}

/// What went wrong, in one sentence, and what can be done about it.
fn trouble(index: usize, c: &Conversation, m: &Message, a: &Answer, words: String, hub: &Hub, cx: &App) -> Div {
    let look = Look::of(cx);
    let state = hub.state(cx);
    let w = state.words();
    let (conversation, answer) = (c.id.clone(), m.id.clone());
    let place = Place::Conversation(c.id.clone());
    let retry =
        (w.t("Try again", "Coba lagi"), Act::Retry { conversation: conversation.clone(), answer: answer.clone() });
    let more = (w.t("Continue", "Lanjutkan"), Act::Continue(conversation.clone()));
    let another = (w.t("Choose another model", "Pilih model lain"), Act::Show(Overlay::Models(place)));
    let settled = matches!(a.end(), Some(End::Refused(why)) if state.is_settled(why));
    let mut acts: Vec<(&'static str, Act)> = match a.end() {
        Some(End::Refused(Refusal::Balance { .. })) => vec![
            (w.t("Add credit", "Tambah saldo"), Act::AddCredit),
            (w.t("Use a shorter answer", "Pakai jawaban lebih pendek"), Act::Shorter { conversation, answer }),
        ],
        Some(End::Refused(why @ (Refusal::Cap { .. } | Refusal::KeyStopped))) => {
            // A paused key does not go on with a higher cap. What it needs stands in its own line.
            let first = if matches!(why, Refusal::KeyStopped) {
                w.t("Open the key", "Buka kuncinya")
            } else {
                w.t("Change the cap", "Ubah batasnya")
            };
            vec![
                (first, Act::OpenKey(state.spending_key().map(|k| k.id))),
                (w.t("Use another key", "Pakai kunci lain"), Act::Go(crate::model::View::Keys)),
            ]
        }
        Some(End::Refused(Refusal::TooLong)) => vec![(w.t("New conversation", "Percakapan baru"), Act::New), another],
        Some(End::Refused(Refusal::ModelAway)) => vec![another, retry],
        Some(End::Refused(Refusal::TooFast | Refusal::Other(_)) | End::Failed(Failure::Ours | Failure::Other(_))) => {
            vec![retry]
        }
        Some(End::Failed(Failure::Busy)) => vec![retry, another],
        Some(End::Broken | End::CutOff) => vec![more, retry],
        Some(End::Length) => vec![more],
        _ => Vec::new(),
    };
    // What was in the way is gone: the same question can go out again as it is.
    if let Some(End::Refused(Refusal::Balance { .. } | Refusal::Cap { .. } | Refusal::KeyStopped)) = a.end()
        && settled
    {
        let retry = Act::Retry { conversation: c.id.clone(), answer: m.id.clone() };
        acts.insert(0, (w.t("Try again", "Coba lagi"), retry));
    }
    let off = why_not(state);
    let stopped = matches!(a.end(), Some(End::Refused(_) | End::Failed(_)));
    let can = !c.is_running() && !c.read_only && c.path().last().is_some_and(|last| last.id == m.id);
    div()
        .flex()
        .items_start()
        .gap(look.s(14.0))
        .p(look.s(16.0))
        .bg(look.code)
        .when(stopped, |d| d.child(div().pt(px(1.0)).child(tiles::icon(Fill::Stopped, look.s(20.0), cx))))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(look.s(12.0))
                .child(
                    div()
                        .id(("trouble", index))
                        .role(Role::Alert)
                        .aria_label(SharedString::from(words.clone()))
                        .test_support()
                        .text_size(look.s(size::BODY))
                        .line_height(look.s(23.0))
                        .child(words),
                )
                .when(can && !acts.is_empty(), |d| {
                    d.child(div().flex().flex_wrap().gap(look.s(8.0)).children(acts.into_iter().enumerate().map(
                        |(n, (words, act))| {
                            let asks = matches!(act, Act::Retry { .. } | Act::Continue(_) | Act::Shorter { .. });
                            let button =
                                parts::button(("repair", index * 10 + n), words, Weight::Plain, cx, hub.on(act));
                            parts::usable(button, off.filter(|_| asks))
                        },
                    )))
                }),
        )
}
