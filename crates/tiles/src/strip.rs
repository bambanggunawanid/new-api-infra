use blance_money::Micros;
use serde::Serialize;

use crate::floor::{Account, Floor, Place};
use crate::lay::{Area, Rect, Way};
use crate::share::{MOST_TILES, Steps, share, tile_count, unit};
use crate::slot::Fill;

/// A stretch of one pattern in a strip.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Part {
    pub fill: Fill,
    pub area: Area,
}

/// Where a strip is cut because its cap is far beyond the shared scale.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Break {
    /// First open column.
    pub at: u32,
    /// Open columns.
    pub columns: u32,
}

/// Money as a short floor: one cap, one key, one request, or the operator's month.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Strip {
    pub unit: Micros,
    pub way: Way,
    pub across: u32,
    /// Length of the drawing. All strips of one [`Scale`] have the same, so they share one scale on the page.
    pub along: u32,
    /// Parts without tiles are left out.
    pub parts: Vec<Part>,
    pub broken: Option<Break>,
}

/// The columns after a break, and the open ones.
const TAIL: u32 = 4;
const GAP: u32 = 2;

impl Strip {
    fn of(parts: &[(Fill, Micros)], tiles: u32, unit: Micros, across: u32, along: Option<u32>, way: Way) -> Self {
        let amounts: Vec<Micros> = parts.iter().map(|p| p.1).collect();
        let counts = share(&amounts, tiles);
        let parts = consecutive(parts.iter().zip(counts).map(|(p, n)| (p.0, n)), 0, across, way);
        let along = along.unwrap_or(tiles.div_ceil(across * 2) * 2);
        Self { unit, way, across, along, parts, broken: None }
    }

    pub const fn size(&self) -> (u32, u32) {
        match self.way {
            Way::Columns => (self.along, self.across),
            Way::Rows => (self.across, self.along),
        }
    }

    pub fn tiles(&self) -> u32 {
        self.parts.iter().map(|p| p.area.tiles).sum()
    }

    pub fn tiles_of(&self, fill: Fill) -> u32 {
        self.parts.iter().filter(|p| p.fill == fill).map(|p| p.area.tiles).sum()
    }

    /// Where the drawing ends, 0 to 1: the place for the cap line and its words.
    pub fn end(&self) -> f64 {
        let last = self.parts.iter().flat_map(|p| &p.area.rects).map(|r| match self.way {
            Way::Columns => r.x + r.w,
            Way::Rows => r.y + r.h,
        });
        f64::from(last.max().unwrap_or(0)) / f64::from(self.along.max(1))
    }
}

fn consecutive(parts: impl Iterator<Item = (Fill, u32)>, start: u32, across: u32, way: Way) -> Vec<Part> {
    let mut at = start;
    let mut out = Vec::new();
    for (fill, n) in parts.filter(|p| p.1 > 0) {
        out.push(Part { fill, area: Area::new(at, n, across, way) });
        at += n;
    }
    out
}

/// A key's cap and what happened to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cap {
    pub cap: Micros,
    pub spent: Micros,
    /// Set aside for running requests of this key.
    pub held: Micros,
}

impl Cap {
    /// Spent, held and left; always adds up to the cap, or to what was spent if the cap was lowered below it.
    fn parts(&self, fill: Fill) -> [(Fill, Micros); 3] {
        let spent = self.spent.minus_or_zero(Micros::ZERO);
        let held = self.held.minus_or_zero(Micros::ZERO).min(self.cap.minus_or_zero(spent));
        let left = self.cap.minus_or_zero(spent.saturating_add(held));
        [(fill, spent), (Fill::Held, held), (Fill::Gold, left)]
    }
}

/// A mark on the axis above the strips.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Tick {
    pub amount: Micros,
    /// 0 to 1 along the strips.
    pub at: f64,
}

/// One scale for every cap on the Keys page, and for "Your credit" as the first row.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Scale {
    pub unit: Micros,
    pub across: u32,
    pub along: u32,
    /// The largest amount drawn whole. Larger ones are drawn with a break.
    pub limit: Micros,
    pub ticks: Vec<Tick>,
}

impl Scale {
    /// Chooses the scale for these caps (all keys, not only the page shown) and the balance. `across` is 4 for normal
    /// rows and 2 for compact ones; `along` is the number of columns.
    ///
    /// An amount above 25 times the middle one is far beyond the rest: it would press every other strip down to a few
    /// tiles, so it is drawn with a break. When that would break more than a quarter of the strips, the large amounts
    /// are the normal ones and set the scale themselves.
    pub fn new(amounts: &[Micros], across: u32, along: u32) -> Self {
        const FAR: i64 = 25;
        let (across, along) = (across.clamp(1, 16), along.clamp(12, 200).next_multiple_of(2));
        let mut sorted: Vec<Micros> = amounts.iter().copied().filter(|a| a.is_positive()).collect();
        sorted.sort_unstable();
        let at = |i: usize| sorted.get(i).copied().unwrap_or(Micros::ZERO);
        let far = at(sorted.len().saturating_sub(1) / 2).get().saturating_mul(FAR);
        let normal = sorted.partition_point(|a| a.get() <= far);
        let limit = if (sorted.len() - normal) * 4 > sorted.len() + 3 {
            at(sorted.len() - 1)
        } else {
            at(normal.saturating_sub(1))
        };
        let unit = unit(limit, across * along, Steps::Fine);
        Self { unit, across, along, limit, ticks: ticks(Micros::new(unit.get() * i64::from(across * along))) }
    }

    /// The strip of one key.
    pub fn cap(&self, cap: &Cap, fill: Fill) -> Strip {
        self.strip(cap.parts(fill))
    }

    /// "Your credit" at the same scale.
    pub fn credit(&self, balance: Micros, held: Micros) -> Strip {
        self.strip(Cap { cap: balance, spent: Micros::ZERO, held }.parts(Fill::Gold))
    }

    fn strip(&self, parts: [(Fill, Micros); 3]) -> Strip {
        let whole = parts.iter().fold(Micros::ZERO, |sum, p| sum.saturating_add(p.1));
        let tiles = tile_count(whole, self.unit);
        if tiles <= self.across * self.along {
            return Strip::of(&parts, tiles, self.unit, self.across, Some(self.along), Way::Columns);
        }
        // A strip that is cut is not to scale any more. It still shows the right proportion of spent and left, because
        // that is what people read first: with 2 % spent it must not look full.
        let head = (self.along - TAIL - GAP) * self.across;
        let amounts = parts.map(|p| p.1);
        let mut before = head;
        let mut ends = [(Fill::Gold, 0); 3];
        let mut begins = ends;
        for (i, tiles) in share(&amounts, head + TAIL * self.across).into_iter().enumerate() {
            let here = tiles.min(before);
            before -= here;
            begins[i] = (parts[i].0, here);
            ends[i] = (parts[i].0, tiles - here);
        }
        let mut drawn = consecutive(begins.into_iter(), 0, self.across, Way::Columns);
        let from = (self.along - TAIL) * self.across;
        drawn.extend(consecutive(ends.into_iter(), from, self.across, Way::Columns));
        Strip {
            unit: self.unit,
            way: Way::Columns,
            across: self.across,
            along: self.along,
            parts: drawn,
            broken: Some(Break { at: self.along - TAIL - GAP, columns: GAP }),
        }
    }
}

/// Three to six round marks from zero.
fn ticks(whole: Micros) -> Vec<Tick> {
    let mut step = Micros::rupiah(10).get();
    'search: loop {
        for factor in [1, 2, 5] {
            if whole.get() / step.saturating_mul(factor) <= 5 {
                step = step.saturating_mul(factor);
                break 'search;
            }
        }
        step = step.saturating_mul(10);
    }
    (0..=whole.get() / step)
        .map(|n| Tick { amount: Micros::new(n * step), at: (n * step) as f64 / whole.get().max(1) as f64 })
        .collect()
}

/// One key as a tall runner: spent tiles from the top, gold at the end. At most `most` tiles.
pub fn runner(cap: &Cap, fill: Fill, across: u32, most: u32) -> Strip {
    let across = across.clamp(1, 64);
    let parts = cap.parts(fill);
    let whole = parts.iter().fold(Micros::ZERO, |sum, p| sum.saturating_add(p.1));
    let unit = unit(whole, most, Steps::Coarse);
    Strip::of(&parts, tile_count(whole, unit), unit, across, None, Way::Rows)
}

/// One request: what it cost so far in the key's pattern, and the rest of the hold: framed gold while it runs, plain
/// gold once it is returned. `largest` is the largest hold in the same list, so the strips can be compared.
pub fn request(held: Micros, used: Micros, settled: bool, fill: Fill, largest: Micros) -> Strip {
    // Two rows: one course of whole figures, calm enough for a list.
    const ACROSS: u32 = 2;
    const ALONG: u32 = 32;
    let unit = unit(largest.max(held).max(used), ACROSS * ALONG, Steps::Fine);
    let used = used.minus_or_zero(Micros::ZERO);
    let rest = held.minus_or_zero(used);
    let parts = [(fill, used), (if settled { Fill::Gold } else { Fill::Held }, rest)];
    let tiles = tile_count(used.saturating_add(rest), unit);
    Strip::of(&parts, tiles, unit, ACROSS, Some(ALONG), Way::Columns)
}

/// Spending per day as columns of a key's own tiles, two wide and at most `rows` high, standing on one line.
/// Part `n` belongs to amount `n`; days without spending have no tiles.
pub fn daily(amounts: &[Micros], fill: Fill, rows: u32) -> Strip {
    const PITCH: u32 = 4;
    let rows = rows.clamp(2, 40).next_multiple_of(2);
    let largest = amounts.iter().copied().max().unwrap_or(Micros::ZERO);
    let unit = unit(largest, rows * 2, Steps::Fine);
    let days = u32::try_from(amounts.len()).unwrap_or(0).min(MOST_TILES / PITCH);
    let part = |(x, amount): (u32, &Micros)| {
        let n = tile_count(*amount, unit).min(rows * 2);
        let (full, odd) = (n / 2, n % 2);
        let mut rects = Vec::with_capacity(2);
        if full > 0 {
            rects.push(Rect { x, y: rows - full, w: 2, h: full });
        }
        if odd > 0 {
            rects.push(Rect { x, y: rows - full - 1, w: 1, h: 1 });
        }
        Part { fill, area: Area { start: 0, tiles: n, rects } }
    };
    let parts = (0..days).map(|day| day * PITCH).zip(amounts).map(part).collect();
    Strip {
        unit,
        way: Way::Columns,
        across: rows,
        along: (days * PITCH).saturating_sub(PITCH - 2),
        parts,
        broken: None,
    }
}

/// The thin strip of the floor under a page header: each key once, held money, gold.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Line {
    /// Fill, start and end; positions are parts of the width, 0 to 1. Empty without money.
    pub parts: Vec<(Fill, f64, f64)>,
}

impl Line {
    pub fn new(account: &Account) -> Self {
        // Whole steps of a quarter percent, so small amounts stay visible and the parts meet exactly.
        const PARTS: u32 = 400;
        let legend = Floor::lay(account, &Place::phone()).legend;
        let amounts: Vec<Micros> = legend.iter().map(|s| s.amount).collect();
        let mut at = 0u32;
        let parts = legend
            .iter()
            .zip(share(&amounts, PARTS))
            .map(|(entry, n)| {
                let start = at;
                at += n;
                (entry.fill, f64::from(start) / f64::from(PARTS), f64::from(at) / f64::from(PARTS))
            })
            .collect();
        Self { parts }
    }
}

/// The operator's month: what customers spent, divided into where it went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Month {
    /// What customers spent.
    pub spent: Micros,
    pub provider_cost: Micros,
    pub fees: Micros,
    pub refunds: Micros,
}

impl Month {
    /// What is kept; below zero when the month lost money.
    pub fn kept(&self) -> Micros {
        Micros::new(
            self.spent
                .get()
                .saturating_sub(self.provider_cost.get())
                .saturating_sub(self.fees.get())
                .saturating_sub(self.refunds.get()),
        )
    }

    /// The floor of the month. In a month with a loss there is no gold, and the costs are longer than what came in.
    pub fn lay(&self, across: u32, most: u32) -> Strip {
        let parts = [
            (Fill::Cost, self.provider_cost.minus_or_zero(Micros::ZERO)),
            (Fill::Fee, self.fees.minus_or_zero(Micros::ZERO)),
            (Fill::Refund, self.refunds.minus_or_zero(Micros::ZERO)),
            (Fill::Gold, self.kept().minus_or_zero(Micros::ZERO)),
        ];
        let whole = parts.iter().fold(Micros::ZERO, |sum, p| sum.saturating_add(p.1));
        let unit = unit(whole, most, Steps::Coarse);
        Strip::of(&parts, tile_count(whole, unit), unit, across.clamp(1, 64), None, Way::Columns)
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::Slot;
    use crate::floor::sample;

    const RING: Fill = Fill::Key(Slot(0));

    fn cap(cap: i64, spent: i64, held: i64) -> Cap {
        Cap { cap: Micros::rupiah(cap), spent: Micros::rupiah(spent), held: Micros::rupiah(held) }
    }

    fn rp(amounts: &[i64]) -> Vec<Micros> {
        amounts.iter().map(|&a| Micros::rupiah(a)).collect()
    }

    fn cells(strip: &Strip) -> Vec<(u32, u32)> {
        let rects = strip.parts.iter().flat_map(|p| &p.area.rects);
        rects.flat_map(|r| (r.x..r.x + r.w).flat_map(move |x| (r.y..r.y + r.h).map(move |y| (x, y)))).collect()
    }

    #[test]
    fn sample_keys_share_one_scale() {
        let scale = Scale::new(&rp(&[407_500, 163_000, 48_900, 32_600, 16_300, 8_150, 202_268]), 4, 48);
        assert_eq!((scale.unit, scale.limit), (Micros::rupiah(2_500), Micros::rupiah(407_500)));
        let ticks: Vec<_> = scale.ticks.iter().map(|t| t.amount.whole_rupiah()).collect();
        assert_eq!(ticks, [0, 100_000, 200_000, 300_000, 400_000]);
        let big = scale.cap(&cap(407_500, 297_964, 2_480), RING);
        assert_eq!((big.tiles_of(RING), big.tiles_of(Fill::Held), big.tiles_of(Fill::Gold)), (119, 1, 43));
        let stopped = scale.cap(&cap(48_900, 48_900, 0), RING);
        assert_eq!((stopped.tiles(), stopped.tiles_of(Fill::Gold)), (20, 0));
        // "Near its cap" still shows a gold tile.
        assert_eq!(scale.cap(&cap(32_600, 32_599, 0), RING).tiles_of(Fill::Gold), 1);
        assert_eq!(scale.credit(Micros::rupiah(202_268), Micros::rupiah(2_880)).tiles(), 81);
        assert_eq!(big.broken, None);
    }

    #[test]
    fn a_far_larger_cap_is_broken() {
        let scale = Scale::new(&rp(&[8_150, 50_000_000, 202_268]), 4, 48);
        assert_eq!(scale.limit, Micros::rupiah(202_268));
        let huge = scale.cap(&cap(50_000_000, 100_000, 0), RING);
        assert_eq!(huge.broken, Some(Break { at: 42, columns: 2 }));
        assert!(cells(&huge).iter().all(|c| !(42..44).contains(&c.0)));
        // The parts keep their proportion: a five-hundredth is spent, so one tile of 184.
        assert_eq!((huge.tiles_of(RING), huge.tiles()), (1, 46 * 4));
        // Nearly used up: only the end piece shows what is left.
        let near = scale.cap(&cap(50_000_000, 49_998_000, 0), RING);
        assert_eq!(near.tiles_of(Fill::Gold), 1);
        assert_eq!(near.tiles(), 46 * 4);
        // Many large caps set the scale themselves.
        assert_eq!(Scale::new(&rp(&[10_000, 1_000_000, 1_000_000]), 4, 48).limit, Micros::rupiah(1_000_000));
        assert_eq!(Scale::new(&[], 4, 48).unit, Micros::rupiah(10));
    }

    #[test]
    fn one_request() {
        let largest = Micros::rupiah(1_240);
        let running = request(largest, Micros::rupiah(185), false, RING, largest);
        assert_eq!((running.unit, running.tiles_of(RING), running.tiles_of(Fill::Held)), (Micros::rupiah(20), 9, 53));
        let done = request(largest, Micros::rupiah(453), true, RING, largest);
        assert_eq!((done.tiles_of(RING), done.tiles_of(Fill::Gold), done.tiles()), (23, 39, 62));
        let waiting = request(Micros::rupiah(400), Micros::ZERO, false, RING, largest);
        assert_eq!((waiting.tiles(), waiting.tiles_of(RING)), (20, 0));
    }

    #[test]
    fn a_runner_and_daily_columns() {
        let tall = runner(&cap(407_500, 297_964, 0), RING, 16, 416);
        assert_eq!((tall.unit, tall.size()), (Micros::rupiah(1_000), (16, 26)));
        assert_eq!((tall.tiles_of(RING), tall.tiles_of(Fill::Gold)), (298, 110));
        let days = daily(&rp(&[14_100, 24_600, 0, 100]), RING, 8);
        assert_eq!(days.unit, Micros::rupiah(2_000));
        assert_eq!(days.parts.iter().map(|p| p.area.tiles).collect::<Vec<_>>(), [7, 12, 0, 1]);
        assert_eq!(days.size(), (14, 8));
    }

    #[test]
    fn the_operators_month() {
        let month = Month {
            spent: Micros::rupiah(9_480_000),
            provider_cost: Micros::rupiah(6_120_000),
            fees: Micros::rupiah(341_000),
            refunds: Micros::rupiah(60_000),
        };
        assert_eq!(month.kept(), Micros::rupiah(2_959_000));
        let floor = month.lay(8, 240);
        assert_eq!(floor.unit, Micros::rupiah(50_000));
        let of = |fill| floor.tiles_of(fill);
        assert_eq!([of(Fill::Cost), of(Fill::Fee), of(Fill::Refund), of(Fill::Gold)], [123, 7, 1, 59]);
        let loss = Month { spent: Micros::rupiah(5_000_000), ..month };
        assert!(loss.kept().is_negative());
        assert_eq!(loss.lay(8, 240).tiles_of(Fill::Gold), 0);
    }

    #[test]
    fn the_line_covers_the_whole_width() {
        let line = Line::new(&sample());
        assert_eq!(line.parts.len(), 6);
        assert!((line.parts[0].1).abs() < 1e-9 && (line.parts[5].2 - 1.0).abs() < 1e-9);
        assert!(line.parts.windows(2).all(|w| (w[0].2 - w[1].1).abs() < 1e-12));
    }

    proptest! {
        #[test]
        fn strips_never_overlap_or_leave_the_scale(
            caps in prop::collection::vec((1i64..=1_000_000_000, 0i64..=100, 0i64..=100), 1..200),
            compact in any::<bool>(),
        ) {
            let caps: Vec<Cap> = caps.iter().map(|&(c, s, h)| cap(c, c / 100 * s, c / 100 * h)).collect();
            let amounts: Vec<Micros> = caps.iter().map(|c| c.cap).collect();
            let scale = Scale::new(&amounts, if compact { 2 } else { 4 }, 48);
            let mut broken = 0;
            for c in &caps {
                let strip = scale.cap(c, RING);
                let laid = cells(&strip);
                let unique: std::collections::BTreeSet<_> = laid.iter().collect();
                prop_assert_eq!(laid.len(), unique.len());
                prop_assert!(laid.iter().all(|&(x, y)| x < strip.along && y < strip.across));
                prop_assert_eq!(strip.broken.is_some(), c.cap > scale.limit && tile_count(c.cap, scale.unit) > scale.across * scale.along);
                if strip.broken.is_none() {
                    prop_assert_eq!(strip.tiles(), tile_count(c.cap.max(c.spent), scale.unit));
                }
                broken += usize::from(strip.broken.is_some());
            }
            prop_assert!(broken * 4 <= caps.len() + 3);
        }

        #[test]
        fn requests_add_up(held in 0i64..=100_000_000, used in 0i64..=100_000_000, settled in any::<bool>()) {
            let (held, used) = (Micros::new(held * 7), Micros::new(used * 7));
            let strip = request(held, used, settled, RING, held);
            prop_assert_eq!(strip.tiles(), tile_count(held.max(used), strip.unit));
            prop_assert!(strip.tiles() <= 64);
        }
    }
}
