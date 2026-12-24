use blance_tiles::Theme as Tones;
use blance_tiles::colour::{self, Rgb, contrast};
use blance_tiles::{Colour, Tone};
use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode, highlighter::HighlightTheme};
use gpui_kit::{App, Global, Hsla, Pixels, SharedString, px, rgb};

use super::syntax;

/// Everything is set in this face; it is part of the program.
pub const TEXT_FACE: &str = "Familjen Grotesk";
/// Keys, model ids, times and code.
pub const CODE_FACE: &str = "Atkinson Hyperlegible Mono Tight";
/// Names of parts and other lines between 18 and 26 px: the same letters, a little closer.
pub const TITLE_FACE: &str = "Familjen Grotesk Title";
/// Money and headlines from 32 px: the same letters, set as tight as on the website.
pub const DISPLAY_FACE: &str = "Familjen Grotesk Display";

/// The sizes of type. There are no others, only the balance on Home chooses its own.
pub mod size {
    /// Hints of shortcuts, times, what stands below a name. The smallest there is.
    pub const SMALL: f32 = 13.0;
    /// Beside something more important: prices, receipts, explanations.
    pub const NOTE: f32 = 14.0;
    pub const BODY: f32 = 15.0;
    /// What is read for long: answers, questions, the field.
    pub const READ: f32 = 17.0;
    /// The name of a part, and amounts in lists.
    pub const HEAD: f32 = 19.0;
    pub const TITLE: f32 = 24.0;
    /// The first line of a page.
    pub const PAGE: f32 = 32.0;
    /// The one sentence of an empty page.
    pub const START: f32 = 44.0;
}

/// The colours and sizes of the design, for the theme and text size that are set. One place, so that no view invents
/// a colour of its own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub tones: Tones,
    /// 1.0 at the normal text size.
    pub scale: f32,
    /// Behind everything that is not read for long: the list on the left.
    pub wall: Hsla,
    /// Behind text.
    pub slab: Hsla,
    pub ink: Hsla,
    pub second: Hsla,
    /// A thin line between rows.
    pub rule: Hsla,
    /// The edge of a control: 3 to 1 against the slab.
    pub edge: Hsla,
    /// The frame of the field while somebody writes in it.
    pub active: Hsla,
    /// A light ground for what the pointer is on.
    pub hover: Hsla,
    pub code: Hsla,
    /// The dark course over the floor.
    pub band: Hsla,
    pub on_band: Hsla,
    pub gold: Hsla,
    pub on_gold: Hsla,
    pub gold_text: Hsla,
    /// For what has stopped. Always beside a word and a shape.
    pub stop: Hsla,
    pub select: Hsla,
    pub focus: Hsla,
}

impl Global for Look {}

/// A colour of the tiles as the window wants it.
pub fn paint(c: Rgb) -> Hsla {
    rgb(u32::from_be_bytes([0, c.0, c.1, c.2])).into()
}

/// A colour part of the way from one to another.
fn between(a: Rgb, b: Rgb, part: f64) -> Rgb {
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "between two bytes")]
    let mix = |a: u8, b: u8| (f64::from(a) + (f64::from(b) - f64::from(a)) * part).round() as u8;
    Rgb(mix(a.0, b.0), mix(a.1, b.1), mix(a.2, b.2))
}

impl Look {
    /// The look of a theme at a text size in percent.
    pub fn new(dark: bool, percent: u16) -> Self {
        let tones = if dark { Tones::Dark } else { Tones::Light };
        let room = colour::room(tones);
        // The least of the way from slab to ink that is seen as an edge.
        let edge = (30..90)
            .map(|n| between(room.slab, room.ink, f64::from(n) / 100.0))
            .find(|c| contrast(*c, room.slab) >= 3.05 && contrast(*c, room.wall) >= 3.0)
            .unwrap_or(room.ink);
        let stop = if dark { Rgb::hex(0xFF_9A86) } else { colour::tone(Tone::Stop, None, tones) };
        let sky = Colour::Sky.swatch(tones).body;
        Self {
            tones,
            scale: f32::from(percent) / 100.0,
            wall: paint(room.wall),
            slab: paint(room.slab),
            ink: paint(room.ink),
            second: paint(room.second_ink),
            rule: paint(between(room.slab, room.ink, if dark { 0.16 } else { 0.13 })),
            edge: paint(edge),
            // Nearly white all the time would be the brightest thing in a dark window.
            active: paint(if dark { between(room.slab, room.ink, 0.62) } else { room.ink }),
            hover: paint(between(room.slab, room.ink, if dark { 0.07 } else { 0.05 })),
            code: paint(if dark { between(room.slab, room.wall, 0.62) } else { between(room.slab, room.wall, 0.55) }),
            band: paint(room.band),
            on_band: paint(room.on_band),
            gold: paint(colour::GOLD),
            on_gold: paint(colour::ON_GOLD),
            gold_text: paint(if dark { colour::GOLD } else { Rgb::hex(0x7A_5000) }),
            stop: paint(stop),
            select: paint(sky).opacity(if dark { 0.38 } else { 0.26 }),
            focus: paint(room.ink),
        }
    }

    /// The look that is set.
    pub fn of(cx: &App) -> Self {
        *cx.global::<Self>()
    }

    /// Dark theme.
    pub fn is_dark(&self) -> bool {
        self.tones == Tones::Dark
    }

    /// A size of type, or a measure that must grow with it.
    pub fn s(&self, size: f32) -> Pixels {
        px((size * self.scale * 2.0).round() / 2.0)
    }

    /// Makes this look the one of all windows, for our own drawing and for the parts of the Kit.
    pub fn install(self, cx: &mut App) {
        let mode = if self.is_dark() { ThemeMode::Dark } else { ThemeMode::Light };
        cx.set_global(self);
        Theme::change(mode, None, cx);
        let syntax = syntax::theme(&self).unwrap_or_else(|| HighlightTheme::clone(&cx.theme().highlight_theme));
        Theme::update(cx, |t| {
            t.font_family = SharedString::from(TEXT_FACE);
            t.mono_font_family = SharedString::from(CODE_FACE);
            t.font_size = self.s(16.0);
            t.mono_font_size = self.s(size::NOTE);
            t.radius = px(0.0);
            t.radius_lg = px(0.0);
            t.window_radius = px(0.0);
            t.shadow = false;
            t.focus_ring = false;
            let c = &mut t.colors;
            c.background = self.slab;
            c.foreground = self.ink;
            c.muted = self.code;
            c.muted_foreground = self.second;
            c.border = self.rule;
            c.input = self.edge;
            c.ring = self.focus;
            c.accent = self.hover;
            c.accent_foreground = self.ink;
            c.link = self.ink;
            c.link_hover = self.ink;
            c.link_active = self.ink;
            c.selection = self.select;
            c.caret = self.ink;
            c.popover = self.slab;
            c.popover_foreground = self.ink;
            c.primary = self.ink;
            c.primary_foreground = self.slab;
            c.list = self.slab;
            c.list_hover = self.hover;
            c.list_active = self.hover;
            c.table = self.slab;
            c.table_head = self.slab;
            c.table_head_foreground = self.second;
            c.table_hover = self.hover;
            c.table_row_border = self.rule;
            c.scrollbar = gpui_kit::transparent_black();
            c.scrollbar_thumb = self.ink.opacity(0.28);
            c.scrollbar_thumb_hover = self.ink.opacity(0.5);
            c.window_border = self.edge;
            t.highlight_theme = std::sync::Arc::new(syntax);
        });
        cx.refresh_windows();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn back(c: Hsla) -> Rgb {
        let c = gpui_kit::Rgba::from(c);
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a colour is between 0 and 1")]
        let byte = |v: f32| (v * 255.0).round() as u8;
        Rgb(byte(c.r), byte(c.g), byte(c.b))
    }

    #[test]
    fn text_and_edges_have_enough_contrast_in_both_themes() {
        for dark in [false, true] {
            let look = Look::new(dark, 100);
            let ratio = |a, b| contrast(back(a), back(b));
            for ground in [look.wall, look.slab, look.code, look.hover] {
                for text in [look.ink, look.second, look.stop] {
                    assert!(ratio(text, ground) >= 4.5, "dark {dark}: {:.2}", ratio(text, ground));
                }
            }
            for ground in [look.wall, look.slab] {
                assert!(ratio(look.edge, ground) >= 3.0, "dark {dark}: edge {:.2}", ratio(look.edge, ground));
                assert!(ratio(look.gold_text, ground) >= 4.5);
            }
            assert!(ratio(look.on_gold, look.gold) >= 7.0 && ratio(look.on_band, look.band) >= 7.0);
        }
    }

    /// Every size of type has a name. A number in a view would be one more size than the design knows.
    #[test]
    fn no_view_invents_a_size_of_type() {
        fn look_through(folder: &std::path::Path, wrong: &mut Vec<String>) {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    look_through(&path, wrong);
                } else {
                    let text = std::fs::read_to_string(&path).unwrap();
                    let bad = |l: &&str| {
                        l.split("text_size(look.s(").skip(1).any(|r| r.starts_with(|c: char| c.is_ascii_digit()))
                    };
                    wrong.extend(text.lines().filter(bad).map(|l| format!("{}: {}", path.display(), l.trim())));
                }
            }
        }
        let mut wrong = Vec::new();
        look_through(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui"), &mut wrong);
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn sizes_grow_with_the_text_and_stay_on_half_pixels() {
        assert_eq!(Look::new(false, 100).s(15.0), px(15.0));
        assert_eq!(Look::new(false, 150).s(15.0), px(22.5));
        assert_eq!(Look::new(false, 85).s(13.0), px(11.0));
    }
}
