//! Drawings that are not a floor: requests by hour, how a key reached its cap, time bars, a small line, QR codes.
//!
//! They follow the same idea: one square stands for a fixed number that is printed beside it. Text is never inside a
//! drawing, so it keeps the type size of the page.
#![expect(clippy::needless_pass_by_value, reason = "the template engine hands over values")]

use std::fmt::Write as _;

use blance_common::Ms;
use blance_money::{Micros, text};
use blance_tiles::{Colour, Fill, Slot, share};
use minijinja::value::{Serde, Value};
use minijinja::{Environment, Error, State, context};
use qrcode::{Color, EcLevel, QrCode};
use serde::Deserialize;

use crate::dates::Here;
use crate::draw::{fill_of, part, safe, use_pattern};
use crate::error::wrong;

pub(crate) fn register(env: &mut Environment<'static>) {
    env.add_function("skyline", skyline);
    env.add_function("takings", takings);
    env.add_function("reached", reached);
    env.add_function("time_bar", time_bar);
    env.add_function("time_line", time_line);
    env.add_function("spark", spark);
    env.add_function("squares", squares);
    env.add_function("qr", qr);
}

/// A number with at most one decimal.
fn n(value: f64) -> String {
    let text = format!("{value:.1}");
    text.strip_suffix(".0").map_or(text.clone(), str::to_owned)
}

/// One column of the skyline. `by` holds the requests of the largest keys, in the order of the legend.
#[derive(Clone, Debug, Default, Deserialize)]
struct Hour {
    requests: u32,
    #[serde(default)]
    failed: u32,
    #[serde(default)]
    by: Vec<u32>,
}

/// The smallest of 1, 2, 5, 10 … that keeps `most` at or below `rows` squares.
fn square(most: u32, rows: u32) -> u32 {
    let mut power = 1u32;
    loop {
        for step in [1, 2, 5] {
            let unit = power.saturating_mul(step);
            if most.div_ceil(unit) <= rows || unit == u32::MAX {
                return unit;
            }
        }
        power = power.saturating_mul(10);
    }
}

/// `skyline(hours, tiles)`: requests per hour as stacked squares in the colours of their keys, failures as triangles below
/// the ground line. `tiles` names the keys of `by` from the ground up, the last one may be "other". Two drawings, for wide
/// pages and for phones; a long period puts several hours into one column, and `column_hours` and `tall_hours` say how many.
fn skyline(hours: Serde<Vec<Hour>>, tiles: Vec<Value>) -> Result<Value, Error> {
    let mut families = Vec::with_capacity(tiles.len());
    for tile in &tiles {
        families.push(fill_of(tile)?.colour().unwrap_or(Colour::Grey).name());
    }
    let (column_hours, tall_hours) = (hours_in_one(hours.len(), 168), hours_in_one(hours.len(), 56));
    let grouped = |size: usize| -> Vec<Hour> {
        let sum = |c: &[Hour]| Hour {
            requests: c.iter().map(|h| h.requests).sum(),
            failed: c.iter().map(|h| h.failed).sum(),
            by: (0..families.len()).map(|k| c.iter().filter_map(|h| h.by.get(k)).sum()).collect(),
        };
        hours.chunks(size).map(sum).collect()
    };
    let (wide, unit) = columns(&grouped(column_hours), &families, "sky-wide", 18);
    let (tall, tall_unit) = columns(&grouped(tall_hours), &families, "sky-tall", 45);
    Ok(context! { wide => safe(wide), tall => safe(tall), unit, tall_unit, column_hours, tall_hours })
}

/// How many hours share a column, so that there are at most `most` columns. A day always begins a column.
fn hours_in_one(hours: usize, most: usize) -> usize {
    [1, 2, 3, 4, 6, 8, 12].into_iter().find(|size| hours.div_ceil(*size) <= most).unwrap_or(24)
}

/// Rows above and below the ground.
const UP: u32 = 16;
const DOWN: u32 = 3;
/// Few columns are wide, and their squares as high: then there are fewer rows, so that a single day is no wall. `share` is
/// how high the drawing may be, in percent of its width.
fn rows(columns: usize, share: usize) -> (u32, u32) {
    let most = u32::try_from(columns * share / 100).unwrap_or(UP);
    if most >= UP + DOWN { (UP, DOWN) } else { (most.saturating_sub(2).clamp(4, UP), if most < 8 { 1 } else { DOWN }) }
}

/// Units of a square, its joint included.
const PITCH: u32 = 8;

fn columns(hours: &[Hour], families: &[&str], class: &str, share_of_width: usize) -> (String, u32) {
    let (up, down) = rows(hours.len(), share_of_width);
    let most = hours.iter().map(|h| h.requests).max().unwrap_or(0);
    let unit = square(most, up);
    // No empty rows above the highest column: on a narrow page they would push the list down.
    let up = most.div_ceil(unit).clamp(4, up);
    let fail_unit = square(hours.iter().map(|h| h.failed).max().unwrap_or(0), down);
    // One path for each colour; what no key accounts for lies on top in grey.
    let mut stacks = vec![String::new(); families.len() + 1];
    let mut failed = String::new();
    let ground = up * PITCH;
    for (index, hour) in hours.iter().enumerate() {
        let x = u32::try_from(index).unwrap_or(0) * PITCH;
        let known: u32 = hour.by.iter().sum();
        let amounts = hour.by.iter().copied().chain([hour.requests.saturating_sub(known)]);
        let amounts: Vec<Micros> = amounts.map(|n| Micros::new(i64::from(n))).collect();
        let mut y = ground;
        for (stack, squares) in stacks.iter_mut().zip(share(&amounts, hour.requests.div_ceil(unit))) {
            if squares > 0 {
                y -= squares * PITCH;
                let _ = write!(stack, "M{x} {y}h{PITCH}v{0}h-{PITCH}z", squares * PITCH);
            }
        }
        for row in 0..hour.failed.div_ceil(fail_unit) {
            let _ = write!(failed, "M{x} {}h8l-4 7z", ground + 4 + row * PITCH);
        }
    }
    let width = u32::try_from(hours.len()).unwrap_or(1).max(1) * PITCH;
    let height = (up + down) * PITCH + 4;
    let mut out = format!(
        "<svg class=\"{class}\" viewBox=\"0 0 {width} {height}\" aria-hidden=\"true\"><defs>\
         <pattern id=\"{class}-joint\" width=\"{PITCH}\" height=\"{PITCH}\" patternUnits=\"userSpaceOnUse\">\
         <path class=\"sky-joint\" d=\"M0 .5H8M7.5 0V8\"/></pattern></defs>"
    );
    for (family, d) in families.iter().copied().chain(["grey"]).zip(&stacks).filter(|(_, d)| !d.is_empty()) {
        let _ = write!(out, "<path class=\"t-body tile-{family}\" d=\"{d}\"/>");
    }
    let _ = write!(out, "<path fill=\"url(#{class}-joint)\" d=\"M0 0h{width}v{ground}H0z\"/>");
    if !failed.is_empty() {
        let _ = write!(out, "<path class=\"sky-failed\" d=\"{failed}\"/>");
    }
    out.push_str("</svg>");
    (out, unit)
}

/// `takings(hours)`: the money of a day as it came in, hour by hour, in stacks of gold five tiles wide. `hours` holds the 24
/// amounts of today. Nights are quiet, so the axis begins at 06:00 and earlier money shares one column. A stack is named in
/// thousands of rupiah. Two drawings: every hour, and two hours in one for phones.
fn takings(state: &mut State, hours: Serde<Vec<Micros>>) -> Result<Value, Error> {
    const NIGHT: usize = 6;
    let thousands = |amount: Micros| u32::try_from(amount.whole_rupiah() / 1_000).unwrap_or(0);
    let hours: Vec<u32> = hours.iter().copied().map(thousands).collect();
    let (now, time) = Here::of(state)?.now_of_day();
    let (night, day) = hours.split_at(NIGHT.min(hours.len()));
    let now = now * 24.0 - NIGHT as f64;
    let early = now < 0.0 || night.iter().any(|a| *a > 0);
    let gold = use_pattern(state, Fill::Gold);
    let draw = |size: usize, class: &str| {
        let first = early.then(|| night.iter().sum());
        let amounts: Vec<u32> = first.into_iter().chain(day.chunks(size).map(|c| c.iter().sum())).collect();
        let places = amounts.len().max(1) as f64;
        let ahead = f64::from(u8::from(early));
        let at = |hour: f64| part((ahead + hour / size as f64) / places);
        let (svg, names, unit) = stacks(&amounts, &gold, class);
        let mut marks: Vec<Value> =
            [0, 3, 6, 9, 12, 15].map(|h| context! { x => at(f64::from(h)), name => format!("{:02}:00", h + 6) }).into();
        if early {
            // One hour later, so that the words of the first column have room.
            marks[0] = context! { x => part(0.0), name => "before 06:00" };
        }
        let now = if now < 0.0 { part((1.0 + now / NIGHT as f64) / places) } else { at(now) };
        context! { svg, names, unit, marks, now }
    };
    let (wide, tall) = (draw(1, "takings-wide"), draw(2, "takings-tall"));
    Ok(context! { wide, tall, time })
}

/// Width of a stack and of its place, in units. A tile is 40.
const STACK: u32 = 5;
const PLACE: u32 = STACK * 40 + 20;
/// The highest a stack may be, in courses, before a tile stands for more.
const COURSES: u32 = 16;

fn stacks(amounts: &[u32], gold: &str, class: &str) -> (Value, Vec<Value>, i64) {
    const TILE: u32 = 40;
    // One tile is Rp 5.000 at least, so that the amounts people pay close their stacks.
    let unit = square(amounts.iter().copied().max().unwrap_or(0), STACK * COURSES).max(5);
    let tiles = |amount: u32| (amount + unit / 2) / unit;
    // Two rows stay free above the highest stack for its name.
    let rows = amounts.iter().map(|a| tiles(*a).div_ceil(STACK)).max().unwrap_or(0).max(6) + 2;
    let (width, ground) = (u32::try_from(amounts.len()).unwrap_or(1).max(1) * PLACE, rows * TILE);
    let (mut fills, mut d, mut names) = (String::new(), String::new(), Vec::new());
    for (index, amount) in amounts.iter().enumerate().filter(|(_, a)| **a > 0) {
        let count = tiles(*amount).max(1);
        let x = u32::try_from(index).unwrap_or(0) * PLACE + 10;
        let (full, rest) = (count / STACK, count % STACK);
        let stack = if rest == 0 {
            format!("M0 {ground}V{}h{}V{ground}", ground - full * TILE, STACK * TILE)
        } else {
            let top = ground - (full + 1) * TILE;
            format!("M0 {ground}V{top}h{}v{TILE}h{}V{ground}", rest * TILE, (STACK - rest) * TILE)
        };
        // Each stack has its own origin, so its joints begin at its edge.
        let _ = write!(fills, "<path transform=\"translate({x})\" fill=\"{gold}\" d=\"{stack}\"/>");
        d.push_str(&stack.replacen("M0", &format!("M{x}"), 1));
        names.push(context! {
            x => part(f64::from(x + STACK * TILE / 2) / f64::from(width)),
            y => part(f64::from(ground - count.div_ceil(STACK) * TILE) / f64::from(ground)),
            name => text::count(u64::from(*amount)),
        });
    }
    let drawing = format!(
        "<svg class=\"{class}\" viewBox=\"0 0 {width} {ground}\" aria-hidden=\"true\">{fills}<path class=\"takings-edge\" d=\"{d}\"/></svg>"
    );
    (safe(drawing), names, i64::from(unit) * 1_000)
}

/// What a key had spent at a moment.
#[derive(Clone, Debug, Deserialize)]
struct Step {
    at: Ms,
    spent_idr_micro: Micros,
}

/// How a key ran up to its cap.
#[derive(Clone, Debug, Deserialize)]
struct Story {
    cap_idr_micro: Micros,
    from: Ms,
    to: Ms,
    /// What was spent in all, whenever it grew; at most one entry an hour.
    steps: Vec<Step>,
    stopped_at: Option<Ms>,
    /// The moments of refused requests after that.
    refused: Vec<Ms>,
}

/// `reached(tile, story)`: the way of a key up to its cap, in its own pattern. The words around it are the template's;
/// positions come back as percentages.
fn reached(state: &mut State, slot: u32, story: Serde<Story>) -> Result<Value, Error> {
    const WIDTH: f64 = 1_120.0;
    const HEIGHT: f64 = 240.0;
    /// Room above the cap line for the marks of refused requests.
    const TOP: f64 = 36.0;
    let Story { from, to, steps, stopped_at, refused, .. } = &story.0;
    let length = (to.get() - from.get()).max(1) as f64;
    let x = |at: Ms| ((at.get() - from.get()) as f64 / length).clamp(0.0, 1.0) * WIDTH;
    let cap = story.cap_idr_micro.get().max(1) as f64;
    let y = |spent: Micros| TOP + (1.0 - (spent.get() as f64 / cap).clamp(0.0, 1.0)) * (HEIGHT - TOP);
    let Some(first) = steps.first() else { return Err(wrong("a key that reached its cap has spent something")) };
    let end = stopped_at.map_or(WIDTH, x);
    let mut line = format!("M{} {}", n(x(first.at)), n(y(first.spent_idr_micro)));
    for step in steps.iter().skip(1) {
        let _ = write!(line, "H{}V{}", n(x(step.at).min(end)), n(y(step.spent_idr_micro)));
    }
    let _ = write!(line, "H{}", n(end));
    let area = format!("{line}V{HEIGHT}H{}z", n(x(first.at)));
    let fill = Fill::Key(Slot(slot));
    let pattern = use_pattern(state, fill);
    let family = fill.colour().map_or("grey", Colour::name);
    let mut out = format!(
        "<svg class=\"reached tile-{family}\" viewBox=\"0 0 {WIDTH} {HEIGHT}\" aria-hidden=\"true\">\
         <path fill=\"{pattern}\" d=\"{area}\"/><path class=\"reached-edge\" d=\"{line}\"/>\
         <path class=\"reached-cap\" d=\"M0 {TOP}H{WIDTH}\"/>"
    );
    if stopped_at.is_some() {
        let _ = write!(out, "<path class=\"reached-stop\" d=\"M{} {TOP}V{HEIGHT}\"/>", n(end));
    }
    let mut marks = String::new();
    for at in refused {
        let _ = write!(marks, "M{} 4V{}", n(x(*at)), TOP - 8.0);
    }
    if !marks.is_empty() {
        let _ = write!(out, "<path class=\"reached-refused\" d=\"{marks}\"/>");
    }
    out.push_str("</svg>");
    let days = Here::of(state)?.days(*from, *to);
    let days = days.into_iter().map(|(at, name)| context! { x => part(x(at) / WIDTH), name });
    Ok(context! { svg => safe(out), stopped_from => part(end / WIDTH), days => days.collect::<Vec<_>>() })
}

/// `time_bar(first_token_ms, total_ms, longest_ms)`: waiting, then writing, on the scale of the list. It has no colour of the
/// key: the tile names the key already, and a red bar would read as a failure.
fn time_bar(first: Option<i64>, total: i64, longest: i64) -> Value {
    const WIDTH: f64 = 120.0;
    let longest = longest.max(total).max(1) as f64;
    let at = |ms: i64| (ms.max(0) as f64 / longest) * WIDTH;
    let (first, total) = (at(first.unwrap_or(total)).min(at(total)), at(total).max(2.0));
    safe(format!(
        "<svg class=\"time-bar\" width=\"120\" height=\"12\" viewBox=\"0 0 120 12\" aria-hidden=\"true\">\
         <path class=\"time-wait\" d=\"M0 4h{}v4H0z\"/><path class=\"time-write\" d=\"M{} 0H{}V12H{}z\"/></svg>",
        n(first.max(2.0)),
        n(first.max(2.0).min(total - 1.0)),
        n(total),
        n(first.max(2.0).min(total - 1.0)),
    ))
}

/// `time_line(first_token_ms, total_ms, tile)`: one request from its start to its end, in the key's pattern.
fn time_line(state: &mut State, first: i64, total: i64, slot: u32) -> Value {
    const WIDTH: f64 = 1_280.0;
    let first = (first.max(0) as f64 / total.max(1) as f64).clamp(0.0, 1.0) * WIDTH;
    let first = first.clamp(12.0, WIDTH - 12.0);
    let pattern = use_pattern(state, Fill::Key(Slot(slot)));
    let svg = format!(
        "<svg class=\"time-line\" viewBox=\"0 0 {WIDTH} 80\" aria-hidden=\"true\"><path class=\"time-wait\" d=\"M0 30H{0}V50H0z\"/>\
         <path fill=\"{pattern}\" d=\"M{0} 0H{WIDTH}V80H{0}z\"/></svg>",
        n(first)
    );
    context! { svg => safe(svg), first => part(first / WIDTH) }
}

/// `spark(values, most, late)`: a small line from zero up to `most`, the highest value of all lines of the list, with a line
/// at zero and the last value marked. `late` marks the end of a line that is slower than it should be.
fn spark(values: Vec<f64>, most: f64, late: Option<bool>) -> Value {
    const WIDTH: f64 = 120.0;
    const HEIGHT: f64 = 24.0;
    let step = WIDTH / (values.len().max(2) - 1) as f64;
    let y = |value: f64| HEIGHT - 3.5 - (value / most.max(f64::MIN_POSITIVE)).clamp(0.0, 1.0) * (HEIGHT - 7.0);
    let points: Vec<(f64, f64)> = values.iter().enumerate().map(|(i, v)| (i as f64 * step, y(*v))).collect();
    let line = |points: &[(f64, f64)]| -> String {
        points
            .iter()
            .enumerate()
            .map(|(i, p)| format!("{}{} {}", if i == 0 { 'M' } else { 'L' }, n(p.0), n(p.1)))
            .collect()
    };
    let last = points.last().copied().unwrap_or((0.0, HEIGHT));
    let late = late.unwrap_or(false);
    let end = if late { line(&points[points.len().saturating_sub(3)..]) } else { String::new() };
    safe(format!(
        "<svg class=\"spark{}\" width=\"126\" height=\"24\" viewBox=\"0 0 126 24\" aria-hidden=\"true\"><path class=\"spark-zero\" d=\"M0 23.5H126\"/>\
         <path class=\"spark-line\" d=\"{}\"/><path class=\"spark-line is-end\" d=\"{end}\"/>\
         <path class=\"spark-end\" d=\"M{} {}h6v6h-6z\"/></svg>",
        if late { " is-late" } else { "" },
        line(&points),
        n(last.0),
        n(last.1 - 3.0)
    ))
}

/// `squares(amount, unit)`: an amount without a pattern of its own, for example of a model, as a row of squares.
fn squares(amount: i64, unit: i64) -> Value {
    let count = u32::try_from((amount + unit / 2) / unit.max(1)).unwrap_or(1).clamp(1, 44);
    let mut d = String::new();
    for x in 0..count {
        let _ = write!(d, "M{} 0h8v8h-8z", x * 10);
    }
    let width = count * 10 - 2;
    safe(format!(
        "<svg class=\"squares\" width=\"{width}\" height=\"8\" viewBox=\"0 0 {width} 8\" preserveAspectRatio=\"xMinYMid\" aria-hidden=\"true\"><path d=\"{d}\"/></svg>"
    ))
}

/// `qr(text, says)`: a QR code as one path, dark on light in both themes, with the quiet zone that cameras need.
fn qr(content: &str, says: Option<&str>) -> Result<Value, Error> {
    let says = crate::filters::escape_html(says.unwrap_or("QR code to pay"));
    const QUIET: usize = 4;
    let code = QrCode::with_error_correction_level(content, EcLevel::M).map_err(|error| wrong(error.to_string()))?;
    let width = code.width();
    let dark = code.to_colors();
    let mut d = String::new();
    for (row, cells) in dark.chunks(width).enumerate() {
        let mut column = 0;
        while column < width {
            let length = cells[column..].iter().take_while(|c| **c == Color::Dark).count();
            if length > 0 {
                let _ = write!(d, "M{} {}h{length}v1h-{length}z", column + QUIET, row + QUIET);
            }
            column += length.max(1);
        }
    }
    let size = width + 2 * QUIET;
    Ok(safe(format!(
        "<svg class=\"qr\" viewBox=\"0 0 {size} {size}\" role=\"img\" aria-label=\"{says}\" shape-rendering=\"crispEdges\">\
         <path class=\"qr-ground\" d=\"M0 0h{size}v{size}H0z\"/><path class=\"qr-dark\" d=\"{d}\"/></svg>"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_square_is_a_round_number() {
        for (most, rows, unit) in
            [(0, 16, 1), (12, 12, 1), (13, 12, 2), (118, 12, 10), (121, 12, 20), (3, 3, 1), (4, 3, 2)]
        {
            assert_eq!(square(most, rows), unit, "{most}");
        }
    }

    #[test]
    fn a_single_day_is_no_wall() {
        assert_eq!((rows(168, 18), rows(56, 45)), ((UP, DOWN), (UP, DOWN)), "a week is as it was");
        assert_eq!((rows(51, 18), rows(24, 18), rows(24, 45)), ((7, 3), (4, 1), (8, 3)));
    }

    #[test]
    fn a_long_period_shares_columns() {
        for (hours, wide, tall) in [(24, 1, 1), (168, 1, 3), (336, 2, 6), (720, 6, 24), (744, 6, 24)] {
            assert_eq!((hours_in_one(hours, 168), hours_in_one(hours, 56)), (wide, tall), "{hours}");
        }
    }

    #[test]
    fn a_qr_code_has_its_quiet_zone_and_three_corners() {
        let svg = qr("00020101021226610016ID.CO.EXAMPLE", None).unwrap().to_string();
        assert!(svg.contains("M4 4h7v1h-7z"), "{svg}");
        assert!(!svg.contains("M0 ") || svg.contains("qr-ground"));
        assert!(qr(&"x".repeat(5_000), None).is_err());
    }
}
