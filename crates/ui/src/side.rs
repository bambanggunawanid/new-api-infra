//! Drawings that fill the half of a page beside a form: what a customer has, what a program may spend, how far a task
//! has come.
#![expect(clippy::needless_pass_by_value, reason = "the template engine hands over values")]

use blance_money::{Micros, text};
use blance_tiles::svg::{self, Paint};
use blance_tiles::{Area, Fill, Part, Slot, Steps, Strip, Way, lay, share, tile_count, unit};
use minijinja::value::{Serde, Value};
use minijinja::{Environment, Error, State, context};

use crate::draw::{fill_of, note_strip, safe};
use crate::error::wrong;

pub(crate) fn register(env: &mut Environment<'static>) {
    env.add_function("own_floor", own_floor);
    env.add_function("cap_floor", cap_floor);
    env.add_function("course", course);
}

/// Parts that follow each other from the first tile on.
fn follow(parts: impl IntoIterator<Item = (Fill, u32)>, across: u32, way: Way) -> Vec<Part> {
    let mut start = 0;
    let mut out = Vec::new();
    for (fill, tiles) in parts.into_iter().filter(|(_, tiles)| *tiles > 0) {
        out.push(Part { fill, area: Area { start, tiles, rects: lay(start, tiles, across, way) } });
        start += tiles;
    }
    out
}

/// The drawing fills a place of any shape. `keep` says which corner is never cut.
fn covering(state: &mut State, strip: &Strip, title: &str, keep: &str) -> Value {
    note_strip(state, strip);
    let drawing = svg::strip(strip, title, Paint::Classes);
    safe(drawing.replacen("<svg", &format!("<svg preserveAspectRatio=\"{keep} slice\""), 1))
}

/// `own_floor(page.money)`: what the customer has spent and has left, for a place that is higher than wide. Without credit
/// and without spending it is bare. `unit` is what one tile stands for, when there is one.
fn own_floor(state: &mut State, money: Serde<crate::Money>) -> Value {
    const ACROSS: u32 = 10;
    const MOST: u32 = 160;
    let (balance, held) = (money.balance_idr_micro.max(Micros::ZERO), money.held_idr_micro.max(Micros::ZERO));
    let mut parts: Vec<(Fill, Micros)> =
        money.spent.iter().map(|s| (Fill::Key(Slot(s.tile)), s.amount_idr_micro.max(Micros::ZERO))).collect();
    parts.push((Fill::Held, held.min(balance)));
    parts.push((Fill::Gold, balance.minus_or_zero(held)));
    let amounts: Vec<Micros> = parts.iter().map(|p| p.1).collect();
    let whole = amounts.iter().fold(Micros::ZERO, |sum, amount| sum.saturating_add(*amount));
    let unit = unit(whole, MOST, Steps::Coarse);
    let tiles = tile_count(whole, unit);
    // The place has at least so many rows; what is not credit is floor on which nothing lies.
    let bare = MOST.saturating_sub(tiles);
    let laid = [(Fill::Empty, bare)].into_iter().chain(parts.iter().zip(share(&amounts, tiles)).map(|(p, n)| (p.0, n)));
    let laid = follow(laid, ACROSS, Way::Rows);
    let strip = Strip { unit, way: Way::Rows, across: ACROSS, along: MOST / ACROSS, parts: laid, broken: None };
    let title = format!("{} left of {}", text::rupiah(balance), text::rupiah(whole));
    let unit = (whole > Micros::ZERO).then(|| unit.get());
    context! { svg => covering(state, &strip, &title, "xMinYMax"), unit => unit }
}

/// `cap_floor(50000, 250000)`: an amount as gold on a floor of the largest amount that can be chosen, in whole rupiah.
/// Every amount of one choice has the same tiles, so they can be compared.
fn cap_floor(state: &mut State, amount: i64, largest: i64) -> Value {
    const ACROSS: u32 = 20;
    const MOST: u32 = 260;
    let (amount, largest) = (Micros::rupiah(amount.max(0)), Micros::rupiah(largest.max(amount).max(1)));
    let unit = unit(largest, MOST, Steps::Coarse);
    let gold = tile_count(amount, unit);
    let along = tile_count(largest, unit).max(gold).div_ceil(ACROSS * 2) * 2;
    let parts = follow([(Fill::Gold, gold), (Fill::Empty, along * ACROSS - gold)], ACROSS, Way::Rows);
    let strip = Strip { unit, way: Way::Rows, across: ACROSS, along, parts, broken: None };
    note_strip(state, &strip);
    context! { svg => safe(svg::strip(&strip, &text::rupiah(amount), Paint::Classes)), unit => unit.get() }
}

/// `course(3, "now")`: one step of a task as a course of large tiles, in the pattern of a key or of `stopped`: `laid` when
/// it is done, `now` when it is begun, `bare` when it is still to come. `figure` is one closed figure, and
/// `across` one course in the middle of a bare floor: nothing goes on behind it.
fn course(state: &mut State, what: Value, how: String) -> Result<Value, Error> {
    let fill = fill_of(&what)?;
    let strip = |way, across, along, parts| Strip {
        unit: Micros::ZERO,
        way,
        across,
        along,
        parts: follow(parts, across, way),
        broken: None,
    };
    let begun = |across: u32, along: u32, laid: u32| {
        strip(Way::Columns, across, along, vec![(fill, laid), (Fill::Empty, across * along - laid)])
    };
    let strip = match how.as_str() {
        "laid" => begun(2, 6, 12),
        "now" => begun(2, 6, 4),
        "bare" => begun(2, 6, 0),
        "figure" => begun(4, 4, 16),
        "across" => strip(Way::Rows, 8, 6, vec![(Fill::Empty, 16), (fill, 16), (Fill::Empty, 16)]),
        _ => return Err(wrong(format!("{how:?} is no state of a step"))),
    };
    let drawing = covering(state, &strip, "", "xMinYMid");
    let hidden = drawing.to_string().replacen("role=\"img\" aria-label=\"\"", "aria-hidden=\"true\"", 1);
    Ok(safe(hidden))
}
