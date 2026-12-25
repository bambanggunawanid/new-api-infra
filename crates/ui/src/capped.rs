//! One key in front of its cap, for pages that explain what a cap is: gold up to the last tile, laid request by request.
#![expect(clippy::needless_pass_by_value, reason = "the template engine hands over values")]

use std::fmt::Write as _;

use blance_tiles::{Fill, Rect, Slot, Way, lay, outline, svg};
use minijinja::value::{Kwargs, Value};
use minijinja::{Environment, Error, State, context};

use crate::draw::{safe, use_pattern};
use crate::error::wrong;

pub(crate) fn register(env: &mut Environment<'static>) {
    env.add_function("capped", capped);
}

/// What the requests take beside each other: small ones and large ones. The first nine lead to the second sum, the others
/// to the third. A drawing with few tiles leaves some of them out, but each keeps its number, so that two drawings of the
/// same key run in step.
const EARLY: [u32; 9] = [14, 26, 10, 34, 18, 8, 30, 12, 21];
const LATE: [u32; 3] = [7, 6, 3];

/// Areas that touch must not be smoothed at their edges, or the gold below them shines through as thin lines.
const SHARP: &str = "shape-rendering=\"crispEdges\"";

/// `capped(tile, cap, [spent, later, at the end], unit=500, rows=10)`: a key that has spent these three sums, in whole
/// rupiah. Everything is in one drawing, so that a style sheet can show one of the three or let them follow each other:
///
/// * `.lot.n-1` to `.n-12` is one request: `.lot-hold`, the frame of what was held for it, and `.lot-laid`, what it cost.
///   Requests after the second sum also have the class `is-late`.
/// * `.front.is-1` to `.is-3` is the edge of what is left at each sum, `.lot-front` that after one request.
///
/// As long as something is left, one tile stays gold. `steps` says what is left after each request but the last.
fn capped(state: &mut State, slot: u32, cap: i64, spent: Vec<i64>, options: Kwargs) -> Result<Value, Error> {
    let unit = options.get::<Option<i64>>("unit")?.unwrap_or(500).max(1);
    let rows = options.get::<Option<u32>>("rows")?.unwrap_or(10).clamp(2, 40);
    let title = options.get::<Option<String>>("title")?.unwrap_or_default();
    options.assert_all_used()?;
    let [first, second, third] = spent[..] else { return Err(wrong("capped() takes three sums")) };
    if !(0 <= first && first <= second && second <= third && third <= cap) || cap <= 0 {
        return Err(wrong("the sums of capped() grow up to the cap"));
    }
    let whole = u32::try_from(cap / unit).unwrap_or(u32::MAX).clamp(1, 600);
    let tiles = |sum: i64| {
        let most = if sum < cap { whole - 1 } else { whole };
        u32::try_from((sum + unit / 2) / unit).unwrap_or(whole).min(most)
    };
    let columns = whole.div_ceil(rows * 2) * 2;
    let key = Fill::Key(Slot(slot));
    let (pattern, gold) = (use_pattern(state, key), use_pattern(state, Fill::Gold));
    let area = |start: u32, count: u32| lay(start, count.min(whole.saturating_sub(start)), rows, Way::Columns);

    let mut out = format!(
        "<svg class=\"tile-strip capped\" viewBox=\"0 0 {} {}\" role=\"img\" aria-label=\"{}\">\
         <path {SHARP} fill=\"{gold}\" d=\"{}\"/><path {SHARP} fill=\"{pattern}\" d=\"{}\"/>",
        columns * 40,
        rows * 40,
        svg::escape(&title),
        filled(&area(0, whole)),
        filled(&area(0, tiles(first))),
    );
    let mut steps = Vec::new();
    let ways =
        [(tiles(first), tiles(second), 1, "", EARLY.as_slice()), (tiles(second), tiles(third), 10, " is-late", &LATE)];
    for (from, to, number, late, sizes) in ways {
        for (n, start, count, held) in requests(from, to, whole, sizes) {
            let (n, end) = (number + n, start + count);
            let _ = write!(
                out,
                "<g class=\"lot n-{n}{late}\"><path class=\"lot-hold t-edge is-held\" d=\"{}\"/>\
                 <path class=\"lot-laid\" {SHARP} fill=\"{pattern}\" d=\"{}\"/><path class=\"lot-front t-front\" d=\"{}\"/></g>",
                edge(&area(start, held)),
                filled(&area(start, count)),
                edge(&area(end, whole)),
            );
            steps.push(context! { n, left_idr => cap - i64::from(end) * unit });
        }
    }
    steps.pop();
    for (n, sum) in [first, second, third].into_iter().enumerate() {
        let rest = edge(&area(tiles(sum), whole));
        let _ = write!(out, "<path class=\"front is-{} t-front\" d=\"{rest}\"/>", n + 1);
    }
    out.push_str("</svg>");
    Ok(context! { svg => safe(out), columns, rows, unit_idr => unit, steps })
}

/// Number, start, tiles, and tiles that were held: always more than the request cost, but never more than there is.
fn requests(from: u32, to: u32, whole: u32, sizes: &[u32]) -> Vec<(usize, u32, u32, u32)> {
    let sum = sizes.iter().sum::<u32>().max(1);
    let (mut passed, mut at) = (0, from);
    let mut out = Vec::new();
    for (n, size) in sizes.iter().enumerate() {
        passed += size;
        let end = from + ((to - from) * passed + sum / 2) / sum;
        let count = end - at;
        if count > 0 {
            out.push((n, at, count, (count + count.div_ceil(2)).min(whole - at)));
        }
        at = end;
    }
    out
}

fn filled(rects: &[Rect]) -> String {
    rects.iter().map(|r| format!("M{} {}h{2}v{3}h-{2}z", r.x * 40, r.y * 40, r.w * 40, r.h * 40)).collect()
}

fn edge(rects: &[Rect]) -> String {
    let mut d = String::new();
    for corners in outline(rects) {
        for (n, (x, y)) in corners.into_iter().enumerate() {
            let _ = write!(d, "{}{} {}", if n == 0 { 'M' } else { 'L' }, x * 40, y * 40);
        }
        d.push('z');
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_fill_the_way_exactly_and_hold_more_than_they_cost() {
        for (from, to, whole) in
            [(96, 283, 300), (283, 299, 300), (19, 57, 60), (57, 59, 60), (0, 599, 600), (5, 5, 60)]
        {
            for sizes in [EARLY.as_slice(), &LATE] {
                let lots = requests(from, to, whole, sizes);
                assert_eq!(lots.iter().map(|l| l.2).sum::<u32>(), to - from, "{from} to {to}");
                assert!(lots.windows(2).all(|w| w[0].1 + w[0].2 == w[1].1 && w[0].0 < w[1].0));
                assert!(lots.iter().all(|(_, at, count, held)| held > count && at + held <= whole), "{lots:?}");
            }
        }
    }
}
