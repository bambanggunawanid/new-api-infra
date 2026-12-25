use blance_tiles::Theme;
use blance_tiles::mark::{MarkPaint, mark};
use gpui_kit::{App, Bounds, IntoElement, PathBuilder, Pixels, Point, Styled as _, Window, canvas, point, px};

use super::look::Look;

/// One step of the mark, in its own grid of 80 by 80.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Stroke {
    Move(f32, f32),
    Line(f32, f32),
    /// Radius and end; always clockwise and at most half a circle.
    Arc(f32, f32, f32),
    Close,
}

/// The brand mark, drawn from the same outline as on the website.
pub fn brand(across: Pixels, cx: &App) -> impl IntoElement + use<> {
    let look = Look::of(cx);
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            // The first path is ink, the second one gold: the credit.
            for (path, colour) in outlines().iter().zip([look.ink, look.gold]) {
                paint(path, bounds, colour, window);
            }
        },
    )
    .size(across)
    .flex_none()
}

fn paint(strokes: &[Stroke], bounds: Bounds<Pixels>, colour: gpui_kit::Hsla, window: &mut Window) {
    let unit = bounds.size.width.as_f32() / 80.0;
    let screen = window.scale_factor();
    let snap = |at: f32| (at * screen).round() / screen;
    let to = |x: f32, y: f32| -> Point<Pixels> {
        point(px(snap(bounds.origin.x.as_f32() + x * unit)), px(snap(bounds.origin.y.as_f32() + y * unit)))
    };
    let mut path = PathBuilder::fill();
    for stroke in strokes {
        match *stroke {
            Stroke::Move(x, y) => path.move_to(to(x, y)),
            Stroke::Line(x, y) => path.line_to(to(x, y)),
            Stroke::Arc(r, x, y) => path.arc_to(point(px(r * unit), px(r * unit)), px(0.0), false, true, to(x, y)),
            Stroke::Close => path.close(),
        }
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, colour);
    }
}

fn outlines() -> Vec<Vec<Stroke>> {
    let svg = mark(80, MarkPaint::Fixed(Theme::Light));
    svg.split(" d=\"").skip(1).filter_map(|rest| rest.split('"').next()).map(read).collect()
}

/// Reads the few path commands the mark uses: `M L H V A z`, all in whole coordinates of the page.
fn read(data: &str) -> Vec<Stroke> {
    let mut out = Vec::new();
    let mut at = (0.0f32, 0.0f32);
    let mut rest = data;
    while let Some(letter) = rest.chars().next() {
        rest = rest.get(letter.len_utf8()..).unwrap_or_default();
        let end = rest.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(rest.len());
        let (numbers, after) = rest.split_at(end);
        rest = after;
        let n: Vec<f32> = numbers.split([' ', ',']).filter_map(|t| t.parse().ok()).collect();
        match (letter, &n[..]) {
            ('M', [x, y]) => {
                at = (*x, *y);
                out.push(Stroke::Move(at.0, at.1));
            }
            ('L', [x, y]) => at = (*x, *y),
            ('H', [x]) => at.0 = *x,
            ('V', [y]) => at.1 = *y,
            ('A', [r, _, _, _, _, x, y]) => {
                at = (*x, *y);
                out.push(Stroke::Arc(*r, at.0, at.1));
            }
            ('z', _) => out.push(Stroke::Close),
            _ => {}
        }
        if matches!(letter, 'L' | 'H' | 'V') {
            out.push(Stroke::Line(at.0, at.1));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mark_is_read_whole() {
        let paths = outlines();
        assert_eq!(paths.len(), 2, "ink and gold");
        let closed = |p: &Vec<Stroke>| p.iter().filter(|s| **s == Stroke::Close).count();
        assert_eq!((closed(&paths[0]), closed(&paths[1])), (3, 1), "a letter of four tiles");
        assert!(paths.iter().flatten().any(|s| matches!(s, Stroke::Arc(r, ..) if *r > 10.0)));
    }
}
