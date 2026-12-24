//! Tiles as native paths. One tile is a whole number of device pixels wide or differs from its neighbour by one, so
//! every edge is sharp at any scale of the screen, and the drawing comes from the same figures as on the website.

use std::rc::Rc;

use blance_money::Micros;
use blance_tiles::{
    Area, Break, Detail, Fill, Floor, Part, Rect, Shape, Step, Steps, Strip, Tone, Way, colour, lay, outline, share,
    tile_count, unit,
};
use gpui_kit::{
    App, Bounds, ContentMask, Hsla, IntoElement, PathBuilder, Pixels, Point, Styled as _, Window, canvas, fill, point,
    px, size,
};

use super::look::{Look, paint};

/// Units of one tile in the figures.
const UNIT: f32 = 40.0;

/// Where whole tiles stand on the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Grid {
    left: f32,
    top: f32,
    /// Width of a tile in pixels, not always a whole number.
    tile: f32,
    /// Device pixels in one pixel.
    screen: f32,
}

impl Grid {
    fn snap(self, at: f32) -> f32 {
        (at * self.screen).round() / self.screen
    }

    fn x(self, column: f32) -> f32 {
        self.snap(self.left + column * self.tile)
    }

    fn y(self, row: f32) -> f32 {
        self.snap(self.top + row * self.tile)
    }

    fn bounds(self, r: Rect) -> Bounds<Pixels> {
        let (x, y) = (self.x(r.x as f32), self.y(r.y as f32));
        let (right, low) = (self.x((r.x + r.w) as f32), self.y((r.y + r.h) as f32));
        Bounds::new(point(px(x), px(y)), size(px(right - x), px(low - y)))
    }

    /// A place inside the tile at `column`, `row`: both edges of the tile are on whole device pixels.
    fn inside(self, (column, row): (u32, u32), x: f32, y: f32) -> Point<Pixels> {
        let (left, right) = (self.x(column as f32), self.x((column + 1) as f32));
        let (top, low) = (self.y(row as f32), self.y((row + 1) as f32));
        point(px(left + (right - left) * x / UNIT), px(top + (low - top) * y / UNIT))
    }
}

/// What a drawing needs beside its tiles.
#[derive(Clone, Copy)]
struct Brush {
    grid: Grid,
    look: Look,
    detail: Detail,
}

impl Brush {
    fn new(bounds: Bounds<Pixels>, columns: u32, look: Look, window: &Window) -> Self {
        let screen = window.scale_factor();
        let tile = bounds.size.width.as_f32() / columns.max(1) as f32;
        let grid = Grid { left: bounds.origin.x.as_f32(), top: bounds.origin.y.as_f32(), tile, screen };
        let grid = Grid { left: grid.snap(grid.left), top: grid.snap(grid.top), ..grid };
        Self { grid, look, detail: detail(tile * 2.0 * screen) }
    }

    /// The second step of the blink of held money: an ink square in the middle of every tile. Only gold and ink, because
    /// gold that is mixed with anything looks dirty.
    fn hearts(&self, rects: &[Rect], window: &mut Window) {
        let ink = self.colour(Tone::Ink, Fill::Gold);
        for tile in rects.iter().flat_map(|r| tiles(*r)) {
            let (from, to) = (self.grid.inside(tile, 14.0, 14.0), self.grid.inside(tile, 26.0, 26.0));
            let snap = |p: Point<Pixels>| point(px(self.grid.snap(p.x.as_f32())), px(self.grid.snap(p.y.as_f32())));
            window.paint_quad(fill(Bounds::from_corners(snap(from), snap(to)), ink));
        }
    }

    fn colour(&self, tone: Tone, of: Fill) -> Hsla {
        paint(colour::tone(tone, of.colour(), self.look.tones))
    }

    /// Lays one pattern over some rectangles.
    fn lay(&self, of: Fill, rects: &[Rect], window: &mut Window) {
        let figure = of.figure(self.detail);
        let mut shapes = figure.iter();
        if let Some(ground) = shapes.next() {
            for r in rects {
                window.paint_quad(fill(self.grid.bounds(*r), self.colour(ground.tone, of)));
            }
        }
        let mut quarters: [Vec<&Shape>; 4] = Default::default();
        let mut wide = Vec::new();
        for shape in shapes {
            match quarter(shape).and_then(|q| quarters.get_mut(q)) {
                Some(quarter) => quarter.push(shape),
                None => wide.push(shape),
            }
        }
        // The four tiles of a figure are the same drawing, turned. So the n-th shape of each has one colour and all of
        // them become one path: a floor of hundreds of tiles needs only a handful.
        for layer in 0..quarters.iter().map(Vec::len).max().unwrap_or(0) {
            let mut path = PathBuilder::fill();
            let mut tone = None;
            for (column, row) in rects.iter().flat_map(|r| tiles(*r)) {
                let q = (column % 2 + row % 2 * 2) as usize;
                if let Some(shape) = quarters.get(q).and_then(|q| q.get(layer)) {
                    tone = Some(shape.tone);
                    let (dx, dy) = ((column % 2) as f32 * UNIT, (row % 2) as f32 * UNIT);
                    draw(&mut path, shape, |x, y| self.grid.inside((column, row), x - dx, y - dy));
                }
            }
            if let (Some(tone), Ok(path)) = (tone, path.build()) {
                window.paint_path(path, self.colour(tone, of));
            }
        }
        if !wide.is_empty() {
            self.lay_wide(of, rects, &wide, window);
        }
        self.joints(of, rects, window);
    }

    /// Shapes that reach over more than one tile: whole figures, cut at the edge of each rectangle.
    fn lay_wide(&self, of: Fill, rects: &[Rect], shapes: &[&Shape], window: &mut Window) {
        for r in rects {
            let mask = ContentMask { bounds: self.grid.bounds(*r) };
            window.with_content_mask(Some(mask), |window| {
                for shape in shapes {
                    let mut path = PathBuilder::fill();
                    for row in (r.y / 2 * 2..r.y + r.h).step_by(2) {
                        for column in (r.x / 2 * 2..r.x + r.w).step_by(2) {
                            draw(&mut path, shape, |x, y| {
                                let (right, low) = (u32::from(x >= UNIT), u32::from(y >= UNIT));
                                let tile = (column + right, row + low);
                                self.grid.inside(tile, x - right as f32 * UNIT, y - low as f32 * UNIT)
                            });
                        }
                    }
                    if let Ok(path) = path.build() {
                        window.paint_path(path, self.colour(shape.tone, of));
                    }
                }
            });
        }
    }

    /// The fine lines between tiles, one device pixel wide.
    fn joints(&self, of: Fill, rects: &[Rect], window: &mut Window) {
        let colour = match of {
            Fill::Gold => paint(colour::GOLD_JOINT),
            Fill::Key(_) | Fill::Other => self.colour(Tone::Ink, of).opacity(0.2),
            _ => return,
        };
        if self.grid.tile * self.grid.screen < 9.0 {
            return;
        }
        let thin = px(1.0 / self.grid.screen);
        for r in rects {
            let all = self.grid.bounds(*r);
            for column in r.x + 1..r.x + r.w {
                let at = point(px(self.grid.x(column as f32)), all.origin.y);
                window.paint_quad(fill(Bounds::new(at, size(thin, all.size.height)), colour));
            }
            for row in r.y + 1..r.y + r.h {
                let at = point(all.origin.x, px(self.grid.y(row as f32)));
                window.paint_quad(fill(Bounds::new(at, size(all.size.width, thin)), colour));
            }
        }
    }

    /// The ink line around gold: gold on a light wall has no edge of its own. `thick` is 1, or more for the second step
    /// of the blink.
    fn front(&self, rects: &[Rect], thick: f32, window: &mut Window) {
        let wide = (self.grid.tile / 10.0).clamp(1.0, 3.0) * thick;
        let wide = self.grid.snap(wide).max(1.0 / self.grid.screen);
        let ink = self.colour(Tone::Ink, Fill::Gold);
        // Clockwise around the gold: the line lies inside it, so that it never leaves the drawing.
        let across = |a: (u32, u32), b: (u32, u32)| {
            let x = self.grid.x(a.0 as f32);
            if b.1 > a.1 { (x - wide, x) } else { (x, x + wide) }
        };
        let along = |a: (u32, u32), b: (u32, u32)| {
            let y = self.grid.y(a.1 as f32);
            if b.0 > a.0 { (y, y + wide) } else { (y - wide, y) }
        };
        let mut lay = |x: (f32, f32), y: (f32, f32)| {
            window.paint_quad(fill(Bounds::new(point(px(x.0), px(y.0)), size(px(x.1 - x.0), px(y.1 - y.0))), ink));
        };
        for corners in outline(rects) {
            let round = |n: usize| corners.iter().cycle().skip(n);
            for ((a, b), c) in corners.iter().zip(round(1)).zip(round(2)) {
                let upright = a.0 == b.0;
                if upright {
                    lay(across(*a, *b), (self.grid.y(a.1.min(b.1) as f32), self.grid.y(a.1.max(b.1) as f32)));
                } else {
                    lay((self.grid.x(a.0.min(b.0) as f32), self.grid.x(a.0.max(b.0) as f32)), along(*a, *b));
                }
                // Where the gold steps back the two lines only touch; the square between them closes the corner.
                if upright { lay(across(*a, *b), along(*b, *c)) } else { lay(across(*b, *c), along(*a, *b)) }
            }
        }
    }

    /// The torn edge of a strip that is longer than its place.
    fn teeth(&self, strip: &Strip, cut: Break, window: &mut Window) {
        for (column, way) in [(cut.at, 1.0f32), (cut.at + cut.columns, -1.0)] {
            let tile = if way > 0.0 { column.saturating_sub(1) } else { column };
            for row in 0..strip.across {
                let owner = strip.parts.iter().find(|p| p.area.rects.iter().any(|r| holds(*r, tile, row)));
                let Some(part) = owner else { continue };
                let (x, tip) = (self.grid.x(column as f32), self.grid.tile * 0.45 * way);
                let (top, low) = (self.grid.y(row as f32), self.grid.y((row + 1) as f32));
                let mut path = PathBuilder::fill();
                path.move_to(point(px(x), px(top)));
                path.line_to(point(px(x + tip), px(f32::midpoint(top, low))));
                path.line_to(point(px(x), px(low)));
                path.close();
                if let Ok(path) = path.build() {
                    let tone = if matches!(part.fill, Fill::Gold | Fill::Held) { Tone::Gold } else { Tone::Body };
                    window.paint_path(path, self.colour(tone, part.fill));
                }
            }
        }
    }
}

fn holds(r: Rect, column: u32, row: u32) -> bool {
    (r.x..r.x + r.w).contains(&column) && (r.y..r.y + r.h).contains(&row)
}

/// The right drawing for a figure of this many device pixels.
fn detail(device: f32) -> Detail {
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a length on the screen")]
    Detail::for_figure(device.max(0.0).round() as u32)
}

fn tiles(r: Rect) -> impl Iterator<Item = (u32, u32)> {
    (r.y..r.y + r.h).flat_map(move |row| (r.x..r.x + r.w).map(move |column| (column, row)))
}

/// Which of the four tiles of a figure holds this shape; `None` when it reaches over several.
fn quarter(shape: &Shape) -> Option<usize> {
    let mut of = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    let mut take = |x: f32, y: f32| of = (of.0.min(x), of.1.min(y), of.2.max(x), of.3.max(y));
    for step in &shape.steps {
        match *step {
            Step::Move(x, y) | Step::Line(x, y) => take(x, y),
            // The curves of all figures stay between their ends in the direction that matters here.
            Step::Cubic([.., x, y]) => take(x, y),
            Step::Close => {}
        }
    }
    let half = |low: f32, high: f32| {
        if high <= UNIT {
            Some(0)
        } else if low >= UNIT {
            Some(1)
        } else {
            None
        }
    };
    Some(half(of.0, of.2)? + half(of.1, of.3)? * 2)
}

fn draw(path: &mut PathBuilder, shape: &Shape, to: impl Fn(f32, f32) -> Point<Pixels>) {
    for step in &shape.steps {
        match *step {
            Step::Move(x, y) => path.move_to(to(x, y)),
            Step::Line(x, y) => path.line_to(to(x, y)),
            Step::Cubic([a, b, c, d, x, y]) => path.cubic_bezier_to(to(x, y), to(a, b), to(c, d)),
            Step::Close => path.close(),
        }
    }
}

/// The sign of a key, or of a kind of money: its figure of four tiles with a thin edge.
pub fn icon(of: Fill, across: Pixels, cx: &App) -> impl IntoElement + use<> {
    blinking_icon(of, across, false, cx)
}

/// The same for held money, in the step of the blink that is on now.
pub fn blinking_icon(of: Fill, across: Pixels, blink: bool, cx: &App) -> impl IntoElement + use<> {
    let look = Look::of(cx);
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let brush = Brush::new(bounds, 2, look, window);
            let all = Rect { x: 0, y: 0, w: 2, h: 2 };
            // Held money keeps its four framed tiles while they can be seen.
            brush.lay(of, &[all], window);
            if blink {
                brush.hearts(&[all], window);
            }
            let edge = match of {
                Fill::Gold | Fill::Loose => Tone::GoldEdge,
                Fill::Held => Tone::Frame,
                Fill::Empty => Tone::BedLine,
                Fill::Stopped => Tone::Stop,
                _ => Tone::Dark,
            };
            let colour = brush.colour(edge, of);
            window.paint_quad(gpui_kit::outline(brush.grid.bounds(all), colour, gpui_kit::BorderStyle::Solid));
        },
    )
    .size(across)
    .flex_none()
}

/// The most tiles of the strip in a receipt: two rows of sixteen.
const MONEY: u32 = 32;

/// The strip of one answer: what it cost in the pattern of its key, then what is held of it. `lifted` pairs of columns of
/// the rest have been taken away from the right already. `largest` is the most of all answers beside it, so that they can
/// be compared. Never less than one whole figure, because a part of one looks like dirt.
pub fn money(used: Micros, held: Micros, lifted: u32, of: Fill, largest: Micros) -> Strip {
    let whole = used.max(held);
    let unit = unit(largest.max(whole), MONEY, Steps::Fine);
    let tiles = tile_count(whole, unit).max(4).next_multiple_of(4);
    let counts = share(&[used, whole.minus_or_zero(used)], tiles);
    let used = counts.first().copied().unwrap_or(0).next_multiple_of(4).min(tiles);
    let rest = (tiles - used.min(tiles)).saturating_sub(lifted * 4);
    let part =
        |fill, from, tiles| Part { fill, area: Area { start: from, tiles, rects: lay(from, tiles, 2, Way::Columns) } };
    let parts = [part(of, 0, used), part(Fill::Held, used, rest)];
    Strip {
        unit,
        way: Way::Columns,
        across: 2,
        along: (used + rest).div_ceil(2).max(2),
        parts: parts.into_iter().filter(|p| p.area.tiles > 0).collect(),
        broken: None,
    }
}

/// A strip of tiles: a cap, a request, the days of a key. It is as wide as its place says and as high as follows.
pub fn strip(strip: Strip, tile: Pixels, blink: bool, cx: &App) -> impl IntoElement + use<> {
    let look = Look::of(cx);
    let (columns, rows) = strip.size();
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let brush = Brush::new(bounds, columns, look, window);
            for part in &strip.parts {
                // Held money is one run of gold in one frame here, as on the website: a row of small rings is louder than
                // the money it stands for.
                let fill = if part.fill == Fill::Held { Fill::Gold } else { part.fill };
                brush.lay(fill, &part.area.rects, window);
            }
            let gold: Vec<Rect> = strip
                .parts
                .iter()
                .filter(|p| matches!(p.fill, Fill::Gold | Fill::Held))
                .flat_map(|p| p.area.rects.iter().copied())
                .collect();
            brush.front(&gold, 1.0, window);
            for part in strip.parts.iter().filter(|p| blink && p.fill == Fill::Held) {
                brush.front(&part.area.rects, 2.0, window);
            }
            if let Some(cut) = strip.broken {
                brush.teeth(&strip, cut, window);
            }
        },
    )
    .w(tile * columns as f32)
    .h(tile * rows as f32)
    .flex_none()
}

/// The floor of an account, as wide as its place. `door`: its bare end is the way to more credit.
pub fn floor(floor: Rc<Floor>, width: Pixels, door: bool, blink: bool, cx: &App) -> impl IntoElement + use<> {
    let look = Look::of(cx);
    let (columns, rows) = floor.size();
    let tile = width / columns.max(1) as f32;
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let brush = Brush::new(bounds, columns, look, window);
            if door && floor.door.is_some() {
                // The door takes the whole bare end. A pale notch between gold and door would be a hole in the wall.
                for r in &floor.bare.rects {
                    window.paint_quad(fill(brush.grid.bounds(*r), look.band));
                }
            } else {
                brush.lay(Fill::Empty, &floor.bare.rects, window);
            }
            for run in &floor.runs {
                brush.lay(run.fill, &run.area.rects, window);
            }
            brush.lay(Fill::Gold, &floor.free.rects, window);
            brush.lay(Fill::Held, &floor.held.rects, window);
            if blink {
                brush.hearts(&floor.held.rects, window);
            }
            brush.front(&[&floor.held.rects[..], &floor.free.rects[..]].concat(), 1.0, window);
        },
    )
    .w(width)
    .h(tile * rows as f32)
    .flex_none()
}

/// A row of tiles of one kind, for places without a scale: `count` tiles in `rows` rows.
pub fn field(of: Fill, columns: u32, rows: u32, tile: Pixels, cx: &App) -> impl IntoElement + use<> {
    let look = Look::of(cx);
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let brush = Brush::new(bounds, columns, look, window);
            brush.lay(of, &[Rect { x: 0, y: 0, w: columns, h: rows }], window);
        },
    )
    .w(tile * columns as f32)
    .h(tile * rows as f32)
    .flex_none()
}

#[cfg(test)]
mod tests {
    use blance_tiles::Slot;

    use super::*;

    #[test]
    fn neighbours_meet_on_whole_device_pixels_at_any_scale() {
        for screen in [1.0, 1.25, 1.5, 1.75, 2.0, 2.4] {
            let grid = Grid { left: 264.0, top: 91.3, tile: 916.0 / 46.0, screen };
            for n in 0..46u32 {
                let a = grid.bounds(Rect { x: n, y: 0, w: 1, h: 1 });
                let b = grid.bounds(Rect { x: n + 1, y: 0, w: 1, h: 1 });
                assert!((a.right() - b.left()).as_f32().abs() < 1e-3, "no gap and no overlap");
                let edge = a.right().as_f32() * screen;
                assert!((edge - edge.round()).abs() < 1e-2, "{edge} at {screen}");
                let width = a.size.width.as_f32() * screen;
                assert!((width - grid.tile * screen).abs() <= 1.01, "a tile differs by at most one pixel");
            }
        }
    }

    #[test]
    fn a_strip_of_money_is_whole_figures_and_gives_back_what_was_not_used() {
        let r = Micros::rupiah;
        let of = Fill::Key(Slot(1));
        let small = money(r(14), r(14), 0, of, r(12_000));
        assert_eq!((small.tiles(), small.size()), (4, (2, 2)), "never a crumb");
        let asked = money(r(81), r(612), 0, of, r(612));
        assert!(asked.along <= 16 && asked.tiles_of(Fill::Held) > asked.tiles_of(of));
        let mut before = asked.along;
        for lifted in 1..12 {
            let now = money(r(81), r(612), lifted, of, r(612));
            assert!(now.along <= before && now.tiles_of(of) == asked.tiles_of(of));
            before = now.along;
        }
        assert_eq!(before, asked.tiles_of(of).div_ceil(2).max(2), "only what it cost is left");
    }

    /// The painter draws the n-th shape of all tiles as one path. That is right only while they have one tone.
    #[test]
    fn every_figure_of_the_app_can_be_drawn_in_layers() {
        let keys = (0..Slot::PAIRS).map(|n| Fill::Key(Slot(n)));
        for of in keys.chain([Fill::Other, Fill::Gold, Fill::Held, Fill::Empty, Fill::Loose, Fill::Stopped]) {
            for detail in [Detail::Full, Detail::Small] {
                let figure = of.figure(detail);
                let mut quarters: [Vec<Tone>; 4] = Default::default();
                for shape in &figure[1..] {
                    if let Some(q) = quarter(shape) {
                        quarters[q].push(shape.tone);
                    }
                }
                assert!(quarters.iter().all(|q| *q == quarters[0]), "{of:?} {detail:?}");
            }
        }
    }
}
