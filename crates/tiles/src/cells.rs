//! Floors and strips for terminals: one character per tile, or two tiles per character with half blocks.

use blance_money::Micros;

use crate::colour::{self, Rgb, Theme, contrast, nearest_256, tone};
use crate::floor::Floor;
use crate::lay::Rect;
use crate::pixel::pixel;
use crate::shape::Tone;
use crate::slot::Fill;
use crate::strip::Strip;

/// What a tile looks like in a terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// The key's letter on its colour. Readable without colour, so this is the default.
    Letters,
    /// The motif's sign on its colour.
    Signs,
    /// Two tiles per character as coloured half blocks. Only together with a legend, because colour stands alone here.
    Half,
    /// Every tile two characters wide, drawn in half blocks, so that four of them close the key's figure. The floor of
    /// the website for a terminal with colours. Only together with a legend.
    Figures,
    /// Letters and punctuation from ASCII, for logs, old terminals and screen readers.
    Ascii,
}

/// What the terminal can show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    /// 24-bit colour.
    True,
    /// 256 colours.
    Fixed256,
    /// No colour codes at all: `NO_COLOR`, pipes and files.
    Plain,
}

/// One character cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub glyph: char,
    pub fore: Option<Rgb>,
    pub back: Option<Rgb>,
}

const SPACE: Cell = Cell { glyph: ' ', fore: None, back: None };

/// A block of character cells, row by row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grid {
    pub width: usize,
    pub cells: Vec<Cell>,
}

/// The floor as character cells.
pub fn floor(floor: &Floor, look: Look, theme: Theme) -> Grid {
    let mut areas: Vec<(Fill, &[Rect])> = floor.runs.iter().map(|r| (r.fill, &r.area.rects[..])).collect();
    areas.extend([
        (Fill::Held, &floor.held.rects[..]),
        (Fill::Gold, &floor.free.rects),
        (Fill::Empty, &floor.bare.rects),
    ]);
    draw(floor.size(), &areas, look, theme)
}

/// A strip as character cells.
pub fn strip(strip: &Strip, look: Look, theme: Theme) -> Grid {
    let areas: Vec<(Fill, &[Rect])> = strip.parts.iter().map(|p| (p.fill, &p.area.rects[..])).collect();
    let mut grid = draw(strip.size(), &areas, look, theme);
    if let Some(cut) = strip.broken {
        let at = usize::try_from(cut.at).unwrap_or(0);
        for row in grid.cells.chunks_mut(grid.width.max(1)) {
            for cell in row.iter_mut().skip(at).take(usize::try_from(cut.columns).unwrap_or(0)) {
                cell.glyph = if look == Look::Ascii { '/' } else { '╱' };
            }
        }
    }
    grid
}

/// The cell of one fill, for legends.
pub fn sign(fill: Fill, look: Look, theme: Theme) -> Cell {
    let glyph = match (fill, look) {
        (Fill::Key(slot), Look::Signs) => slot.motif().glyph(),
        (Fill::Key(slot), _) => slot.letter(),
        (Fill::Other, Look::Ascii) => '*',
        (Fill::Other, _) => '▫',
        (Fill::Gold, Look::Ascii) => '.',
        (Fill::Gold, _) => '·',
        (Fill::Held, Look::Ascii) => '#',
        (Fill::Held, _) => '▣',
        (Fill::Stopped, Look::Ascii) => 'x',
        (Fill::Stopped, _) => '▬',
        (Fill::Empty, _) => ' ',
        (Fill::Loose, Look::Ascii) => '+',
        (Fill::Loose, _) => '□',
        (Fill::Cost, _) => '/',
        (Fill::Fee, Look::Ascii) => '%',
        (Fill::Fee, _) => '▚',
        (Fill::Refund, Look::Ascii) => 'o',
        (Fill::Refund, _) => '▪',
    };
    if look == Look::Ascii {
        return Cell { glyph, fore: None, back: None };
    }
    let family = fill.colour();
    let ink = tone(Tone::Ink, None, Theme::Light);
    let (fore, back) = match fill {
        Fill::Gold | Fill::Loose => (tone(Tone::GoldEdge, None, theme), colour::GOLD),
        // A half block has no room for gold and its frame, so the frame's colour stands for both. It is light on dark.
        Fill::Held if look == Look::Half => (colour::GOLD, tone(Tone::Frame, None, theme)),
        // Gold inside an ink frame.
        Fill::Held => (colour::GOLD, ink),
        Fill::Stopped => (tone(Tone::StopPale, None, theme), tone(Tone::Stop, None, theme)),
        Fill::Empty => return SPACE,
        _ => {
            let back = tone(Tone::Body, family, theme);
            let inks =
                [tone(Tone::Pale, family, theme), tone(Tone::Dark, family, theme), Rgb(255, 255, 255), Rgb(0, 0, 0)];
            // The first tone that is readable; pale and dark belong to the key, white and black are the way out.
            let fore = inks.into_iter().find(|&c| contrast(c, back) >= 4.5);
            (fore.unwrap_or(Rgb(255, 255, 255)), back)
        }
    };
    Cell { glyph, fore: Some(fore), back: Some(back) }
}

/// A piece of one pattern, one line high, for the legend beside [`Look::Figures`].
pub fn swatch(fill: Fill, columns: usize, theme: Theme) -> Grid {
    // The middle of the figure says more than its edge.
    let point = |x: usize, y: usize| Some(pixel(fill, x, y, theme));
    let cells = (0..columns.min(80)).map(|x| Cell { glyph: '▀', fore: point(x, 1), back: point(x, 2) }).collect();
    Grid { width: columns.min(80), cells }
}

/// The day strip above a floor made with [`crate::Place::terminal`], as wide as the floor.
pub fn day_line(floor: &Floor) -> String {
    day_line_over(floor, usize::try_from(floor.size().0).unwrap_or(0))
}

/// [`day_line`] over a grid that is `width` characters wide, for [`Look::Figures`].
pub fn day_line_over(floor: &Floor, width: usize) -> String {
    let mut line = vec![' '; width];
    for label in &floor.labels {
        let at = position(label.start, width);
        for (cell, c) in line.iter_mut().skip(at).zip(label.text.chars()) {
            *cell = c;
        }
    }
    line.into_iter().collect::<String>().trim_end().to_owned()
}

fn position(part: f64, width: usize) -> usize {
    // Counted instead of cast: the number of whole columns before the position.
    let width_f = f64::from(u32::try_from(width).unwrap_or(0));
    (0..width).take_while(|&i| f64::from(u32::try_from(i).unwrap_or(0)) + 0.999 < part * width_f).count()
}

/// A bar of `width` characters for one key in a list: spent, held, left.
pub fn bar(spent: Micros, held: Micros, cap: Micros, fill: Fill, width: u32, look: Look, theme: Theme) -> Grid {
    let left = cap.minus_or_zero(spent.saturating_add(held));
    let fills = [fill, Fill::Held, Fill::Gold];
    let counts = crate::share::share(&[spent, held, left], width.clamp(1, 400));
    let mut cells = Vec::new();
    for (fill, n) in fills.into_iter().zip(counts) {
        cells.extend((0..n).map(|_| sign(fill, look, theme)));
    }
    Grid { width: cells.len(), cells }
}

fn draw((width, height): (u32, u32), areas: &[(Fill, &[Rect])], look: Look, theme: Theme) -> Grid {
    let size = |n: u32| usize::try_from(n).unwrap_or(0);
    let (width, height) = (size(width), size(height));
    if look == Look::Figures {
        return figures(width, height, areas, theme);
    }
    let mut tiles = vec![SPACE; width * height];
    for (fill, rects) in areas {
        let cell = sign(*fill, look, theme);
        for r in *rects {
            for y in size(r.y)..size(r.y + r.h) {
                let row = y * width;
                if let Some(cells) = tiles.get_mut(row + size(r.x)..row + size(r.x + r.w)) {
                    cells.fill(cell);
                }
            }
        }
    }
    if look != Look::Half || width == 0 {
        return Grid { width, cells: tiles };
    }
    let rows: Vec<&[Cell]> = tiles.chunks(width).collect();
    let mut cells = Vec::with_capacity(tiles.len() / 2 + width);
    for pair in rows.chunks(2) {
        for x in 0..width {
            let above = pair.first().and_then(|row| row.get(x)).and_then(|c| c.back);
            let below = pair.get(1).and_then(|row| row.get(x)).and_then(|c| c.back);
            cells.push(match (above, below) {
                (None, None) => SPACE,
                (None, below) => Cell { glyph: '▄', fore: below, back: None },
                (above, below) => Cell { glyph: '▀', fore: above, back: below },
            });
        }
    }
    Grid { width, cells }
}

/// Every tile is 2 by 2 points; a character shows two points, one above the other, which makes them square.
fn figures(width: usize, height: usize, areas: &[(Fill, &[Rect])], theme: Theme) -> Grid {
    let size = |n: u32| usize::try_from(n).unwrap_or(0);
    let mut cells = vec![SPACE; width * 2 * height];
    for (fill, rects) in areas.iter().filter(|(fill, _)| *fill != Fill::Empty) {
        for r in *rects {
            for (y, x) in
                (size(r.y)..size(r.y + r.h)).flat_map(|y| (size(r.x) * 2..size(r.x + r.w) * 2).map(move |x| (y, x)))
            {
                if let Some(cell) = cells.get_mut(y * width * 2 + x) {
                    let point = |y: usize| Some(pixel(*fill, x, y, theme));
                    *cell = Cell { glyph: '▀', fore: point(y * 2), back: point(y * 2 + 1) };
                }
            }
        }
    }
    Grid { width: width * 2, cells }
}

impl Grid {
    /// The lines to print. Colours are only set where they change, and every line ends with a reset.
    pub fn lines(&self, depth: Depth) -> Vec<String> {
        let mut out = Vec::new();
        for row in self.cells.chunks(self.width.max(1)) {
            let mut line = String::new();
            let mut now = (None, None);
            for cell in row {
                let next = (cell.fore, cell.back);
                if depth != Depth::Plain && next != now {
                    line.push_str("\u{1b}[0");
                    for (code, colour) in [("38", next.0), ("48", next.1)] {
                        match (colour, depth) {
                            (Some(Rgb(r, g, b)), Depth::True) => line.push_str(&format!(";{code};2;{r};{g};{b}")),
                            (Some(c), _) => line.push_str(&format!(";{code};5;{}", nearest_256(c))),
                            (None, _) => {}
                        }
                    }
                    line.push('m');
                    now = next;
                }
                line.push(cell.glyph);
            }
            if now != (None, None) {
                line.push_str("\u{1b}[0m");
            }
            out.push(line.trim_end().to_owned());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Slot;
    use crate::floor::{Place, sample};

    #[test]
    fn the_sample_in_plain_text() {
        let laid = Floor::lay(&sample(), &Place::terminal(56, 6));
        let grid = floor(&laid, Look::Ascii, Theme::Dark);
        let text = format!("{}\n{}", day_line(&laid), grid.lines(Depth::Plain).join("\n"));
        let golden = include_str!("../tests/golden/terminal.txt");
        assert_eq!(text, golden.trim_end_matches('\n'), "\n{text}\n");
    }

    #[test]
    fn colour_codes() {
        let laid = Floor::lay(&sample(), &Place::terminal(56, 6));
        for look in [Look::Letters, Look::Signs, Look::Half] {
            for theme in Theme::BOTH {
                let grid = floor(&laid, look, theme);
                let height = if look == Look::Half { 3 } else { 6 };
                assert_eq!((grid.width, grid.cells.len()), (56, 56 * height));
                for depth in [Depth::True, Depth::Fixed256] {
                    for line in grid.lines(depth) {
                        assert!(line.ends_with("\u{1b}[0m") && line.starts_with("\u{1b}["));
                        assert_eq!(line.contains(";2;"), depth == Depth::True);
                    }
                }
                assert!(!grid.lines(Depth::Plain).concat().contains('\u{1b}'));
            }
        }
    }

    #[test]
    fn figures_are_two_characters_for_each_tile() {
        let laid = Floor::lay(&sample(), &Place::terminal(40, 8));
        for theme in Theme::BOTH {
            let grid = floor(&laid, Look::Figures, theme);
            let (letters, wide) = (floor(&laid, Look::Letters, theme), laid.size().0 as usize);
            assert_eq!((grid.width, grid.cells.len()), (wide * 2, wide * 2 * 8));
            assert!(day_line_over(&laid, grid.width).chars().count() <= grid.width);
            for (at, cell) in grid.cells.iter().enumerate() {
                let tile = letters.cells[at / (wide * 2) * wide + at % (wide * 2) / 2];
                assert_eq!(cell.back.is_some(), tile.back.is_some(), "a figure where a tile lies: {at}");
            }
        }
    }

    #[test]
    fn letters_are_readable_on_every_key() {
        for theme in Theme::BOTH {
            for n in 0..60 {
                let cell = sign(Fill::Key(Slot(n)), Look::Letters, theme);
                assert!(contrast(cell.fore.unwrap(), cell.back.unwrap()) >= 4.5, "{theme:?} {n}");
            }
            for fill in [Fill::Other, Fill::Held, Fill::Stopped, Fill::Cost, Fill::Fee, Fill::Refund] {
                let cell = sign(fill, Look::Letters, theme);
                assert!(contrast(cell.fore.unwrap(), cell.back.unwrap()) >= 3.0, "{theme:?} {fill:?}");
            }
        }
    }

    #[test]
    fn a_bar_shows_every_part() {
        let rp = Micros::rupiah;
        let grid = bar(rp(28_851), rp(400), rp(32_600), Fill::Key(Slot(2)), 20, Look::Ascii, Theme::Dark);
        assert_eq!(grid.lines(Depth::Plain), ["CCCCCCCCCCCCCCCCC#.."]);
    }
}
