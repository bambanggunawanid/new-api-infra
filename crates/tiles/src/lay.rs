use std::collections::BTreeMap;

use serde::Serialize;

/// Which way the money runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Way {
    /// Wide floors: a fixed number of rows, columns are laid from left to right.
    Columns,
    /// Phones: a fixed number of columns, rows are laid from top to bottom.
    Rows,
}

/// A rectangle in whole tiles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub const fn tiles(self) -> u32 {
        self.w * self.h
    }
}

/// Consecutive tiles of one kind: the first one, how many, and the few rectangles they fill.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Area {
    pub start: u32,
    pub tiles: u32,
    pub rects: Vec<Rect>,
}

impl Area {
    pub(crate) fn new(start: u32, tiles: u32, across: u32, way: Way) -> Self {
        Self { start, tiles, rects: lay(start, tiles, across, way) }
    }
}

/// The rectangles of `tiles` tiles from number `start`; at most five.
///
/// Tiles are laid in lanes two wide: left, right, next row. So every four tiles close one figure, and the money still
/// runs in time order.
pub fn lay(start: u32, tiles: u32, across: u32, way: Way) -> Vec<Rect> {
    let across = across.max(1);
    let lane = across * 2;
    let end = start + tiles;
    let mut out = Vec::with_capacity(5);
    let mut at = start;
    while at < end {
        let (x, inside, left) = (at / lane * 2, at % lane, end - at);
        let (y, right) = (inside / 2, inside % 2);
        let rect = if right == 1 || left == 1 {
            Rect { x: x + right, y, w: 1, h: 1 }
        } else if inside == 0 && left >= lane {
            Rect { x, y: 0, w: left / lane * 2, h: across }
        } else {
            Rect { x, y, w: 2, h: (left.min(lane - inside)) / 2 }
        };
        at += rect.tiles();
        out.push(match way {
            Way::Columns => rect,
            Way::Rows => Rect { x: rect.y, y: rect.x, w: rect.h, h: rect.w },
        });
    }
    out
}

/// The edge of a set of rectangles as closed corner lists, for the ink line around gold or held tiles.
pub fn outline(rects: &[Rect]) -> Vec<Vec<(u32, u32)>> {
    let mut cells = std::collections::BTreeSet::new();
    for r in rects {
        for x in r.x..r.x + r.w {
            cells.extend((r.y..r.y + r.h).map(|y| (x, y)));
        }
    }
    // Every edge between a tile and no tile, clockwise, by its starting corner.
    let mut edges: BTreeMap<(u32, u32), Vec<(u32, u32)>> = BTreeMap::new();
    let has = |x: Option<u32>, y: Option<u32>| matches!((x, y), (Some(x), Some(y)) if cells.contains(&(x, y)));
    for &(x, y) in &cells {
        let mut edge = |open: bool, from, to| {
            if open {
                edges.entry(from).or_default().push(to);
            }
        };
        edge(!has(Some(x), y.checked_sub(1)), (x, y), (x + 1, y));
        edge(!has(Some(x + 1), Some(y)), (x + 1, y), (x + 1, y + 1));
        edge(!has(Some(x), Some(y + 1)), (x + 1, y + 1), (x, y + 1));
        edge(!has(x.checked_sub(1), Some(y)), (x, y + 1), (x, y));
    }
    let mut loops = Vec::new();
    while let Some((&first, _)) = edges.first_key_value() {
        let mut corners: Vec<(u32, u32)> = vec![first];
        let mut at = first;
        while let Some(next) = edges.get_mut(&at).and_then(Vec::pop) {
            if edges.get(&at).is_some_and(Vec::is_empty) {
                edges.remove(&at);
            }
            if next == first {
                break;
            }
            corners.push(next);
            at = next;
        }
        let n = corners.len();
        let straight = |i: usize| {
            let (a, b, c) = (corners[(i + n - 1) % n], corners[i], corners[(i + 1) % n]);
            (a.0 == b.0 && b.0 == c.0) || (a.1 == b.1 && b.1 == c.1)
        };
        loops.push((0..n).filter(|&i| !straight(i)).map(|i| corners[i]).collect());
    }
    loops
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn cells(rects: &[Rect]) -> Vec<(u32, u32)> {
        rects.iter().flat_map(|r| (r.x..r.x + r.w).flat_map(move |x| (r.y..r.y + r.h).map(move |y| (x, y)))).collect()
    }

    /// Every start and length on small floors: the exact tiles, none twice, at most five rectangles.
    #[test]
    fn runs_cover_exactly_their_tiles() {
        for across in 1..9u32 {
            for start in 0..40 {
                for tiles in 0..70 {
                    let rects = lay(start, tiles, across, Way::Columns);
                    assert!(rects.len() <= 5, "{across} {start} {tiles}: {rects:?}");
                    let laid = cells(&rects);
                    let set: BTreeSet<_> = laid.iter().copied().collect();
                    assert_eq!(laid.len(), set.len());
                    let want: BTreeSet<_> =
                        (start..start + tiles).map(|i| (i / (2 * across) * 2 + i % 2, i % (2 * across) / 2)).collect();
                    assert_eq!(set, want, "{across} {start} {tiles}");
                    let turned: BTreeSet<_> = cells(&lay(start, tiles, across, Way::Rows)).into_iter().collect();
                    assert_eq!(turned, want.iter().map(|&(x, y)| (y, x)).collect());
                }
            }
        }
    }

    #[test]
    fn outlines_keep_only_corners() {
        assert_eq!(outline(&lay(0, 8, 2, Way::Columns)), [[(0, 0), (4, 0), (4, 2), (0, 2)]]);
        // Three tiles in a corner shape.
        assert_eq!(outline(&lay(0, 3, 2, Way::Columns)), [[(0, 0), (2, 0), (2, 1), (1, 1), (1, 2), (0, 2)]]);
        assert!(outline(&[]).is_empty());
    }

    /// The area inside the outline is the number of tiles, whatever the shape.
    #[test]
    fn outlines_enclose_the_run() {
        for start in 0..24 {
            for tiles in 1..60 {
                let mut twice = 0i64;
                for corners in outline(&lay(start, tiles, 5, Way::Columns)) {
                    for (a, b) in corners.iter().zip(corners.iter().cycle().skip(1)) {
                        twice += i64::from(a.0) * i64::from(b.1) - i64::from(b.0) * i64::from(a.1);
                    }
                }
                assert_eq!(twice, i64::from(tiles) * 2, "{start} {tiles}");
            }
        }
    }
}
