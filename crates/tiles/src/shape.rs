use serde::Serialize;

/// Which colour of its fill a shape has. Themes give the tones their colours, so a drawing never names a colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    /// The key's own colour, the ground of its tile.
    Body,
    /// Its light partner, for the figure.
    Pale,
    /// Its deep partner, for the second figure.
    Dark,
    Gold,
    /// The dark gold line around loose tiles.
    GoldEdge,
    /// The deep ink around gold.
    Ink,
    /// The outermost line of a held tile, so its frame also shows on a dark wall.
    Frame,
    /// The floor before anything is laid.
    Bed,
    BedLine,
    Stop,
    StopPale,
}

/// One step of a path. Coordinates are in tile units: one tile is 40, a figure of four tiles is 80.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub enum Step {
    Move(f32, f32),
    Line(f32, f32),
    Cubic([f32; 6]),
    Close,
}

/// A closed, filled area. Shapes are painted in order; later ones lie on top.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Shape {
    pub tone: Tone,
    pub steps: Vec<Step>,
}

/// Length of the handles that make a cubic curve a quarter circle.
const ARC: f32 = 0.552_285;

impl Shape {
    pub(crate) fn poly(tone: Tone, corners: &[(f32, f32)]) -> Self {
        let mut steps = Vec::with_capacity(corners.len() + 1);
        for (i, &(x, y)) in corners.iter().enumerate() {
            steps.push(if i == 0 { Step::Move(x, y) } else { Step::Line(x, y) });
        }
        steps.push(Step::Close);
        Self { tone, steps }
    }

    pub(crate) fn rect(tone: Tone, x: f32, y: f32, w: f32, h: f32) -> Self {
        Self::poly(tone, &[(x, y), (x + w, y), (x + w, y + h), (x, y + h)])
    }

    /// A quarter disc of radius `r` in the corner `(cx, cy)` of a tile; both are 0 or 40.
    pub(crate) fn quarter(tone: Tone, cx: f32, cy: f32, r: f32) -> Self {
        let (dx, dy) = (if cx > 0.0 { -r } else { r }, if cy > 0.0 { -r } else { r });
        Self {
            tone,
            steps: vec![
                Step::Move(cx, cy),
                Step::Line(cx + dx, cy),
                Step::Cubic([cx + dx, cy + dy * ARC, cx + dx * ARC, cy + dy, cx, cy + dy]),
                Step::Close,
            ],
        }
    }

    /// The quarter of a diamond in a corner of a tile.
    pub(crate) fn wedge(tone: Tone, cx: f32, cy: f32, r: f32) -> Self {
        let (dx, dy) = (if cx > 0.0 { -r } else { r }, if cy > 0.0 { -r } else { r });
        Self::poly(tone, &[(cx, cy), (cx + dx, cy), (cx, cy + dy)])
    }

    /// The same shape after quarter turns clockwise around the middle of its tile, moved by `(dx, dy)`.
    #[must_use]
    pub fn turned(&self, quarter_turns: u8, dx: f32, dy: f32) -> Self {
        let turn = |x: f32, y: f32| {
            let (x, y) = match quarter_turns % 4 {
                0 => (x, y),
                1 => (40.0 - y, x),
                2 => (40.0 - x, 40.0 - y),
                _ => (y, 40.0 - x),
            };
            (x + dx, y + dy)
        };
        let steps = self
            .steps
            .iter()
            .map(|step| match *step {
                Step::Move(x, y) => {
                    let (x, y) = turn(x, y);
                    Step::Move(x, y)
                }
                Step::Line(x, y) => {
                    let (x, y) = turn(x, y);
                    Step::Line(x, y)
                }
                Step::Cubic([a, b, c, d, e, f]) => {
                    let ((a, b), (c, d), (e, f)) = (turn(a, b), turn(c, d), turn(e, f));
                    Step::Cubic([a, b, c, d, e, f])
                }
                Step::Close => Step::Close,
            })
            .collect();
        Self { tone: self.tone, steps }
    }

    /// Path data for the `d` attribute of an SVG path, with at most two decimals.
    pub fn path_data(&self) -> String {
        let mut out = String::with_capacity(self.steps.len() * 10);
        for step in &self.steps {
            match *step {
                Step::Move(x, y) => write_step(&mut out, 'M', &[x, y]),
                Step::Line(x, y) => write_step(&mut out, 'L', &[x, y]),
                Step::Cubic(c) => write_step(&mut out, 'C', &c),
                Step::Close => out.push('z'),
            }
        }
        out
    }
}

fn write_step(out: &mut String, letter: char, numbers: &[f32]) {
    out.push(letter);
    for (i, n) in numbers.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(&number(f64::from(*n)));
    }
}

/// A number for an SVG attribute: at most two decimals, no trailing zeros, no "-0".
pub(crate) fn number(n: f64) -> String {
    let text = format!("{n:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" { "0".to_owned() } else { text.to_owned() }
}
