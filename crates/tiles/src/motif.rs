use serde::{Deserialize, Serialize};

use crate::shape::{Shape, Step, Tone};

/// How much a drawing shows. Small drawings leave out what would turn to dust.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Detail {
    /// A figure of 24 px and more.
    Full,
    /// A figure under 24 px: 14 px icons, the 10 px line under a page header.
    Small,
}

impl Detail {
    /// The right drawing for a figure (two by two tiles) of this many pixels.
    pub const fn for_figure(px: u32) -> Self {
        if px < 24 { Self::Small } else { Self::Full }
    }
}

/// The patterns of the keys. Each is drawn once, on one tile of 40 units, and turned so that four neighbours close one
/// figure and the outer corners close a second one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Motif {
    Ring,
    Star,
    Weave,
    Petal,
    Wave,
    Mill,
    Cross,
    Lattice,
    Kite,
    Arch,
}

const P: Tone = Tone::Pale;
const D: Tone = Tone::Dark;
const B: Tone = Tone::Body;

impl Motif {
    pub const ALL: [Self; 10] = [
        Self::Ring,
        Self::Star,
        Self::Weave,
        Self::Petal,
        Self::Wave,
        Self::Mill,
        Self::Cross,
        Self::Lattice,
        Self::Kite,
        Self::Arch,
    ];

    /// The word for people and for CSS ids.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Ring => "ring",
            Self::Star => "star",
            Self::Weave => "weave",
            Self::Petal => "petal",
            Self::Wave => "wave",
            Self::Mill => "mill",
            Self::Cross => "cross",
            Self::Lattice => "lattice",
            Self::Kite => "kite",
            Self::Arch => "arch",
        }
    }

    /// A sign from the oldest shared terminal character set, close to the figure.
    pub const fn glyph(self) -> char {
        match self {
            Self::Ring => '○',
            Self::Star => '☼',
            Self::Weave => '▒',
            Self::Petal => '♣',
            Self::Wave => '≈',
            Self::Mill => '►',
            Self::Cross => '╬',
            Self::Lattice => '◊',
            Self::Kite => '▲',
            Self::Arch => '∩',
        }
    }

    /// Clockwise quarter turns of the tile at the top left, top right, bottom left and bottom right of a figure.
    pub const fn turns(self) -> [u8; 4] {
        match self {
            // Straps go over at one end and under at the other.
            Self::Weave => [0, 3, 1, 2],
            // A crest, then a trough; the next course runs parallel.
            Self::Wave => [0, 2, 0, 2],
            // Every course is shifted by one tile.
            Self::Arch => [3, 2, 2, 3],
            _ => [0, 1, 3, 2],
        }
    }

    /// The drawing of the one tile at the top left of a figure, on a ground of [`Tone::Body`].
    pub fn tile(self, detail: Detail) -> Vec<Shape> {
        let small = detail == Detail::Small;
        let c = 40.0;
        match self {
            Self::Ring if small => {
                vec![Shape::quarter(P, c, c, 33.0), Shape::quarter(B, c, c, 16.0), Shape::quarter(D, 0.0, 0.0, 17.0)]
            }
            Self::Ring => vec![
                Shape::quarter(P, c, c, 32.0),
                Shape::quarter(B, c, c, 22.0),
                star(P, c, 16.0, 6.0),
                Shape::quarter(D, 0.0, 0.0, 21.0),
                Shape::quarter(P, 0.0, 0.0, 9.0),
            ],
            Self::Star if small => {
                vec![star(P, c, 38.0, 22.0), Shape::wedge(B, c, c, 13.0), Shape::wedge(D, 0.0, 0.0, 15.0)]
            }
            Self::Star => vec![
                star(P, c, 38.0, 24.0),
                Shape::poly(B, &EIGHT_INNER),
                star(P, c, 14.5, 8.0),
                Shape::wedge(D, 0.0, 0.0, 17.0),
                Shape::wedge(P, 0.0, 0.0, 7.0),
            ],
            Self::Weave => weave(small),
            Self::Petal if small => vec![leaf(P), half_leaf(D)],
            Self::Petal => {
                let mut out = vec![leaf(P), half_leaf(D)];
                for (x, y) in [(c, 0.0), (0.0, c)] {
                    out.push(Shape::wedge(P, x, y, 8.0));
                }
                out
            }
            Self::Wave if small => vec![band(P, 20.0)],
            Self::Wave => vec![band(P, 20.0), band(D, 7.0)],
            Self::Mill => vec![
                Shape::poly(P, &[(0.0, 0.0), (c, 0.0), (c, c)]),
                Shape::poly(D, &[(0.0, 0.0), (0.0, c), (20.0, 20.0)]),
            ],
            Self::Cross => {
                let mut out = vec![Shape::poly(P, &CROSS)];
                if small {
                    out.push(Shape::rect(D, 0.0, 0.0, 14.0, 14.0));
                } else {
                    out.extend([Shape::rect(D, 30.0, 30.0, 10.0, 10.0), Shape::rect(D, 0.0, 0.0, 12.0, 12.0)]);
                }
                out
            }
            Self::Lattice if small => vec![Shape::wedge(P, c, c, 40.0), Shape::wedge(D, c, c, 24.0)],
            Self::Lattice => vec![
                Shape::wedge(P, c, c, 40.0),
                Shape::wedge(D, c, c, 28.0),
                Shape::wedge(P, c, c, 14.0),
                Shape::wedge(P, 0.0, 0.0, 13.0),
            ],
            Self::Kite if small => vec![Shape::wedge(D, 0.0, 0.0, 24.0), star4(P, c, 39.0, 13.0)],
            Self::Kite => vec![
                Shape::wedge(D, 0.0, 0.0, 26.0),
                star4(P, 0.0, 13.0, 4.5),
                star4(P, c, 39.0, 12.0),
                Shape::wedge(B, c, c, 9.0),
            ],
            Self::Arch if small => vec![Shape::quarter(P, 0.0, 0.0, 36.0), Shape::quarter(D, 0.0, 0.0, 18.0)],
            Self::Arch => vec![
                Shape::quarter(P, 0.0, 0.0, 37.0),
                Shape::quarter(B, 0.0, 0.0, 27.0),
                Shape::quarter(D, 0.0, 0.0, 16.0),
            ],
        }
    }

    /// The whole figure of 80 by 80 units: ground and four turned tiles.
    pub fn figure(self, detail: Detail) -> Vec<Shape> {
        four(B, &self.tile(detail), self.turns())
    }
}

/// Repeats a tile four times with its turns, on one ground.
pub(crate) fn four(ground: Tone, tile: &[Shape], turns: [u8; 4]) -> Vec<Shape> {
    let mut out = vec![Shape::rect(ground, 0.0, 0.0, 80.0, 80.0)];
    for (turn, (dx, dy)) in turns.into_iter().zip([(0.0, 0.0), (40.0, 0.0), (0.0, 40.0), (40.0, 40.0)]) {
        out.extend(tile.iter().map(|shape| shape.turned(turn, dx, dy)));
    }
    out
}

/// The one pattern for all keys that are not among the largest.
pub(crate) fn other(detail: Detail) -> Vec<Shape> {
    let mut out = vec![Shape::poly(P, &[(40.0, 2.0), (25.0, 2.0), (2.0, 25.0), (2.0, 40.0), (40.0, 40.0)])];
    if detail == Detail::Small {
        out.extend([Shape::poly(B, &[(40.0, 12.0), (12.0, 40.0), (40.0, 40.0)])]);
    } else {
        out.extend([
            Shape::poly(B, &[(40.0, 7.0), (27.0, 7.0), (7.0, 27.0), (7.0, 40.0), (40.0, 40.0)]),
            Shape::rect(P, 30.0, 30.0, 10.0, 10.0),
            Shape::wedge(D, 0.0, 0.0, 16.0),
        ]);
    }
    out
}

const CROSS: [(f32, f32); 8] =
    [(30.0, 4.0), (40.0, 4.0), (40.0, 40.0), (4.0, 40.0), (4.0, 30.0), (20.0, 30.0), (20.0, 20.0), (30.0, 20.0)];

/// A quarter of a star with eight points and radius 26, turned so that its points fall into the valleys of the big one.
const EIGHT_INNER: [(f32, f32); 6] =
    [(40.0, 40.0), (40.0, 23.0), (30.05, 15.98), (27.98, 27.98), (15.98, 30.05), (23.0, 40.0)];

/// The quarter of an eight-pointed star around the inner corner `c` of the tile.
fn star(tone: Tone, c: f32, outer: f32, inner: f32) -> Shape {
    const DIAGONAL: f32 = std::f32::consts::FRAC_1_SQRT_2;
    let (sin, cos) = (0.382_683 * inner, 0.923_88 * inner);
    Shape::poly(
        tone,
        &[
            (c, c),
            (c, c - outer),
            (c - sin, c - cos),
            (c - outer * DIAGONAL, c - outer * DIAGONAL),
            (c - cos, c - sin),
            (c - outer, c),
        ],
    )
}

/// The quarter of a four-pointed star around a corner of the tile; `waist` is how far its sides are pulled in.
fn star4(tone: Tone, corner: f32, r: f32, waist: f32) -> Shape {
    let s = if corner > 0.0 { -1.0 } else { 1.0 };
    let (c, r, w) = (corner, r * s, waist * s);
    Shape::poly(tone, &[(c, c), (c + r, c), (c + w, c + w), (c, c + r)])
}

/// A leaf from the outer corner to the middle of the figure.
fn leaf(tone: Tone) -> Shape {
    let k = 40.0 * 0.552_285;
    let steps = vec![
        Step::Move(0.0, 0.0),
        Step::Cubic([0.0, k, 40.0 - k, 40.0, 40.0, 40.0]),
        Step::Cubic([40.0, 40.0 - k, k, 0.0, 0.0, 0.0]),
        Step::Close,
    ];
    Shape { tone, steps }
}

/// The half of the leaf on one side of its vein. Two tones make it a cut tile instead of an oval.
fn half_leaf(tone: Tone) -> Shape {
    let k = 40.0 * 0.552_285;
    let steps = vec![
        Step::Move(0.0, 0.0),
        Step::Cubic([0.0, k, 40.0 - k, 40.0, 40.0, 40.0]),
        Step::Line(0.0, 0.0),
        Step::Close,
    ];
    Shape { tone, steps }
}

/// A crest as thick as `thick` that leaves the tile at half its height on both sides.
fn band(tone: Tone, thick: f32) -> Shape {
    let (top, low) = (20.0 - thick / 2.0, 20.0 + thick / 2.0);
    let lift = 13.33;
    Shape {
        tone,
        steps: vec![
            Step::Move(0.0, top),
            Step::Cubic([10.0, top - lift, 30.0, top - lift, 40.0, top]),
            Step::Line(40.0, low),
            Step::Cubic([30.0, low - lift, 10.0, low - lift, 0.0, low]),
            Step::Close,
        ],
    }
}

/// A strap along the diagonal: over the other one in the middle of the figure, under it at the outer corner.
fn weave(small: bool) -> Vec<Shape> {
    let strap = |tone, a: f32| {
        Shape::poly(tone, &[(0.0, 0.0), (a, 0.0), (40.0, 40.0 - a), (40.0, 40.0), (40.0 - a, 40.0), (0.0, a)])
    };
    let (width, gap) = if small { (13.0, 19.0) } else { (12.0, 16.0) };
    let mut out = Vec::new();
    for (x, y) in [(40.0, 0.0), (0.0, 40.0)] {
        out.push(Shape::wedge(D, x, y, if small { 13.0 } else { 17.0 }));
        if !small {
            out.push(Shape::wedge(P, x, y, 7.0));
        }
    }
    out.push(strap(P, width));
    if !small {
        out.push(strap(B, 3.0));
    }
    out.extend([Shape::wedge(B, 0.0, 0.0, gap), Shape::wedge(P, 0.0, 0.0, width)]);
    if !small {
        out.push(Shape::wedge(B, 0.0, 0.0, 3.0));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn points(shape: &Shape) -> Vec<(f32, f32)> {
        let mut out = Vec::new();
        for step in &shape.steps {
            match *step {
                Step::Move(x, y) | Step::Line(x, y) => out.push((x, y)),
                Step::Cubic([a, b, c, d, e, f]) => out.extend([(a, b), (c, d), (e, f)]),
                Step::Close => {}
            }
        }
        out
    }

    #[test]
    fn drawings_stay_inside_their_tile_and_use_two_or_three_colours() {
        for motif in Motif::ALL {
            for detail in [Detail::Full, Detail::Small] {
                let tile = motif.tile(detail);
                for shape in &tile {
                    assert!(matches!(shape.steps.first(), Some(Step::Move(..))));
                    assert_eq!(shape.steps.last(), Some(&Step::Close));
                    for (x, y) in points(shape) {
                        // Handles of the wave may leave the tile, the curve does not.
                        let slack = if motif == Motif::Wave { 3.4 } else { 0.001 };
                        assert!(
                            (-slack..=40.0 + slack).contains(&x) && (-slack..=40.0 + slack).contains(&y),
                            "{motif:?}"
                        );
                    }
                }
                assert!(tile.iter().all(|s| matches!(s.tone, B | P | D)), "{motif:?}");
                assert!(tile.iter().any(|s| s.tone == P), "{motif:?}");
                assert_eq!(motif.figure(detail).len(), 1 + 4 * tile.len());
            }
        }
    }

    /// Where a shape touches the joint between two tiles, the neighbour continues it at the same points.
    #[test]
    fn figures_close_across_the_joints() {
        for motif in Motif::ALL {
            let turns = motif.turns();
            let tile = motif.tile(Detail::Full);
            let on = |turn: u8, vertical: bool, at: f32| {
                let mut hits: Vec<(Tone, i32)> = tile
                    .iter()
                    .map(|s| s.turned(turn, 0.0, 0.0))
                    .flat_map(|s| {
                        points(&s)
                            .into_iter()
                            .filter(move |p| ((if vertical { p.0 } else { p.1 }) - at).abs() < 0.01)
                            .map(move |p| (s.tone, ((if vertical { p.1 } else { p.0 }) * 100.0).round()))
                            .map(|(t, v)| (t, format!("{v}").parse().unwrap_or(-1)))
                            .collect::<Vec<_>>()
                    })
                    .collect();
                hits.sort_unstable();
                hits.dedup();
                hits
            };
            // Blades, petals and straps change colour at the joint on purpose: that is what makes them turn.
            if matches!(motif, Motif::Mill | Motif::Petal | Motif::Weave) {
                continue;
            }
            assert_eq!(on(turns[0], true, 40.0), on(turns[1], true, 0.0), "{motif:?} middle, upright joint");
            assert_eq!(on(turns[1], true, 40.0), on(turns[0], true, 0.0), "{motif:?} outer, upright joint");
            if motif != Motif::Wave && motif != Motif::Arch {
                assert_eq!(on(turns[0], false, 40.0), on(turns[2], false, 0.0), "{motif:?} middle, level joint");
                assert_eq!(on(turns[2], false, 40.0), on(turns[0], false, 0.0), "{motif:?} outer, level joint");
            }
        }
    }
}
