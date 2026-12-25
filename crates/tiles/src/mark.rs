//! The brand mark: a B laid from four tiles. Three are ink; the last one, the lower bowl, is gold: the credit.

use crate::colour::{GOLD, ON_GOLD, Rgb, Theme, room};

const INK: &str = "M4 4H34V38H4zM4 41H34V76H4zM37 4H54A17 17 0 0 1 54 38H37z";
const BOWL: &str = "M37 41H58.5A17.5 17.5 0 0 1 58.5 76H37z";
/// The same letter on a grid of 16, so every edge of the favicon falls on a whole pixel.
const SMALL_INK: &str = "M3 2H7V7H3zM3 8H7V14H3zM8 2H10.5A2.5 2.5 0 0 1 10.5 7H8z";
const SMALL_BOWL: &str = "M8 8H11A3 3 0 0 1 11 14H8z";

/// Who paints the mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkPaint {
    /// For page headers: classes `mark-ink` and `mark-gold` from the page's style sheet.
    Classes,
    Fixed(Theme),
}

/// The mark without ground, for headers; `px` wide and high.
pub fn mark(px: u32, paint: MarkPaint) -> String {
    let (space, ink, gold) = match paint {
        MarkPaint::Classes => ("", "class=\"mark-ink\"".to_owned(), "class=\"mark-gold\"".to_owned()),
        MarkPaint::Fixed(theme) => (
            " xmlns=\"http://www.w3.org/2000/svg\"",
            format!("fill=\"{}\"", room(theme).ink),
            format!("fill=\"{GOLD}\""),
        ),
    };
    format!(
        "<svg{space} class=\"mark\" width=\"{px}\" height=\"{px}\" viewBox=\"0 0 80 80\" aria-hidden=\"true\">\
         <path {ink} d=\"{INK}\"/><path {gold} d=\"{BOWL}\"/></svg>"
    )
}

/// The letter in its light colours on one ink tile, readable on light and on dark tabs.
pub fn favicon() -> String {
    on_ink(32, "0 0 16 16")
}

/// The touch icon, with the wider margin that phones cut into.
pub fn touch_icon() -> String {
    on_ink(180, "-2 -2 20 20")
}

fn on_ink(px: u32, view: &str) -> String {
    let pale: Rgb = room(Theme::Dark).ink;
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{px}\" height=\"{px}\" viewBox=\"{view}\"><path fill=\"{ON_GOLD}\" d=\"M-2-2H18V18H-2z\"/>\
         <path fill=\"{pale}\" d=\"{SMALL_INK}\"/><path fill=\"{GOLD}\" d=\"{SMALL_BOWL}\"/></svg>"
    )
}
