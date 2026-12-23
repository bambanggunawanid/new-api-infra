//! Pictures as PNG: the balance for Telegram, link previews, and any drawing of this crate as pixels.

use std::fmt::Write as _;
use std::sync::{Arc, LazyLock};

use blance_money::text;
use resvg::{tiny_skia, usvg};

use crate::colour::{GOLD, Theme, room};
use crate::day::Lang;
use crate::floor::{Account, Floor, KeyId, LabelRule, Place, When};
use crate::mark::{MarkPaint, mark};
use crate::motif::Detail;
use crate::slot::Fill;
use crate::svg::{Paint, defs, escape, floor, write_icon};

/// Why a picture could not be made.
#[derive(Debug, thiserror::Error)]
pub enum PictureError {
    #[error("the drawing cannot be read")]
    Drawing(#[from] usvg::Error),
    #[error("the picture would have no pixels or too many")]
    Size,
    #[error("the picture could not be packed as PNG")]
    Pack,
}

/// Familjen Grotesk (SIL Open Font License 1.1, see assets/OFL.txt), the page font in two weights.
static FONTS: LazyLock<Arc<usvg::fontdb::Database>> = LazyLock::new(|| {
    let mut fonts = usvg::fontdb::Database::new();
    fonts.load_font_data(include_bytes!("../assets/familjen-grotesk-500.ttf").to_vec());
    fonts.load_font_data(include_bytes!("../assets/familjen-grotesk-700.ttf").to_vec());
    Arc::new(fonts)
});
const FAMILY: &str = "Familjen Grotesk";
/// Largest side of a picture in pixels.
const LARGEST: f32 = 8_192.0;

/// Any SVG with fixed colours as PNG, `scale` pixels per unit.
pub fn render(svg: &str, scale: f32) -> Result<Vec<u8>, PictureError> {
    let options = usvg::Options { font_family: FAMILY.to_owned(), fontdb: FONTS.clone(), ..usvg::Options::default() };
    let tree = usvg::Tree::from_str(svg, &options)?;
    let (width, height) = (tree.size().width() * scale, tree.size().height() * scale);
    if !(1.0..=LARGEST).contains(&width) || !(1.0..=LARGEST).contains(&height) {
        return Err(PictureError::Size);
    }
    let size = tree.size().to_int_size().scale_by(scale).ok_or(PictureError::Size)?;
    let mut pixels = tiny_skia::Pixmap::new(size.width(), size.height()).ok_or(PictureError::Size)?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixels.as_mut());
    pixels.encode_png().map_err(|_| PictureError::Pack)
}

/// The balance as a picture, 1.200 pixels wide: number, forecast, floor with days, and who spent it.
/// `name` gives the name of a key.
pub fn balance(
    account: &Account,
    name: impl Fn(KeyId) -> String,
    theme: Theme,
    lang: Lang,
) -> Result<Vec<u8>, PictureError> {
    render(&balance_svg(account, name, theme, lang), 1.0)
}

fn say<'a>(lang: Lang, en: &'a str, id: &'a str) -> &'a str {
    if lang == Lang::En { en } else { id }
}

/// One line of text. `weight` is 500 or 700.
struct Line<'a> {
    x: f64,
    y: f64,
    px: u32,
    weight: u32,
    fill: String,
    text: &'a str,
}

fn write_text(out: &mut String, line: &Line<'_>) {
    let spacing = if line.px >= 60 { " letter-spacing=\"-0.03em\"" } else { "" };
    let _ = write!(
        out,
        "<text x=\"{}\" y=\"{}\" font-size=\"{}\" font-weight=\"{}\" fill=\"{}\"{spacing}>{}</text>",
        line.x,
        line.y,
        line.px,
        line.weight,
        line.fill,
        escape(line.text)
    );
}

/// Cuts a name to about `width` pixels.
fn cut(name: &str, px: u32, width: f64) -> String {
    // The average letter of this font is a little over half as wide as the type is high.
    let most = (0..60u32).take_while(|n| f64::from(*n) * f64::from(px) * 0.54 < width).count();
    if name.chars().count() <= most {
        name.to_owned()
    } else {
        name.chars().take(most.saturating_sub(1)).chain(['…']).collect()
    }
}

fn balance_svg(account: &Account, name: impl Fn(KeyId) -> String, theme: Theme, lang: Lang) -> String {
    const WIDTH: f64 = 1_200.0;
    const LEFT: f64 = 48.0;
    const STRIP: f64 = 54.0;
    let room = room(theme);
    let labels = LabelRule::Beside { letter: 0.3, air: 0.75 };
    let laid = Floor::lay(account, &Place { labels, lang, ..Place::desktop(account) });
    let (columns, rows) = laid.size();
    let tile = WIDTH / f64::from(columns.max(1));
    let mut out = String::new();
    let mut line = |x: f64, y: f64, px: u32, weight: u32, fill: String, text: &str| {
        let mut one = String::new();
        write_text(&mut one, &Line { x, y, px, weight, fill, text });
        out.push_str(&one);
    };
    let (ink, second) = (room.ink.to_string(), room.second_ink.to_string());

    line(104.0, 73.0, 30, 700, ink.clone(), "BlanceAI");
    line(LEFT - 5.0, 222.0, 136, 700, ink.clone(), &text::rupiah(account.balance));
    let left = say(lang, "left.", "tersisa.");
    let sentence = laid.forecast.sentence(lang);
    line(LEFT, 284.0, 34, 500, ink.clone(), &format!("{left} {sentence}"));

    let top = 326.0;
    let floor_top = top + STRIP;
    let mut days = String::new();
    for (i, label) in laid.labels.iter().enumerate() {
        let (x, end) = (label.start * WIDTH, label.end * WIDTH);
        let colour = match label.when {
            When::Today => {
                let width = end - x;
                let _ = write!(
                    days,
                    "<rect x=\"{x:.1}\" y=\"{top}\" width=\"{width:.1}\" height=\"{STRIP}\" fill=\"{}\"/>",
                    room.wall
                );
                room.ink
            }
            When::Future => GOLD,
            _ => room.on_band,
        };
        if i > 0 && label.when != When::Today && !label.text.is_empty() {
            let _ = write!(
                days,
                "<path stroke=\"{}\" stroke-opacity=\".45\" stroke-width=\"2\" d=\"M{x:.1} {top}v{STRIP}\"/>",
                room.second_ink
            );
        }
        let fill = colour.to_string();
        write_text(&mut days, &Line { x: x + 12.0, y: top + 34.0, px: 20, weight: 700, fill, text: &label.text });
    }
    let floor_height = f64::from(rows) * tile;

    let mut below = String::new();
    let mut y = floor_top + floor_height + 46.0;
    let unit = text::rupiah(laid.unit);
    let note = match lang {
        Lang::En => format!("One tile is {unit}."),
        Lang::Id => format!("Satu ubin bernilai {unit}."),
    };
    write_text(&mut below, &Line { x: LEFT, y, px: 25, weight: 500, fill: second, text: &note });
    y += 32.0;
    let entries: Vec<_> = laid.legend.iter().filter(|s| s.fill != Fill::Gold).collect();
    let count = entries.len();
    for (i, entry) in entries.into_iter().enumerate() {
        let (column, row) =
            (f64::from(u32::try_from(i % 3).unwrap_or(0)), f64::from(u32::try_from(i / 3).unwrap_or(0)));
        let (x, y) = (LEFT + column * 376.0, y + row * 104.0);
        let _ = write!(below, "<g transform=\"translate({x} {y})\">");
        below.push_str("<g transform=\"scale(.95)\">");
        write_icon(&mut below, entry.fill, Detail::Full, 76, Paint::Fixed(theme));
        below.push_str("</g>");
        let title = match (entry.key, entry.fill) {
            (Some(key), _) => name(key),
            (None, Fill::Held) => say(lang, "held for now", "ditahan sementara").to_owned(),
            (None, _) => format!("{} {}", entry.keys, say(lang, "other keys", "kunci lain")),
        };
        let amount = text::rupiah(entry.amount);
        write_text(
            &mut below,
            &Line { x: 94.0, y: 28.0, px: 26, weight: 500, fill: ink.clone(), text: &cut(&title, 26, 264.0) },
        );
        write_text(&mut below, &Line { x: 94.0, y: 67.0, px: 38, weight: 700, fill: ink.clone(), text: &amount });
        below.push_str("</g>");
    }
    let height = y + f64::from(u32::try_from(count.div_ceil(3)).unwrap_or(0)) * 104.0 + 20.0;

    let fills: Vec<Fill> = laid.legend.iter().map(|s| s.fill).chain([Fill::Gold, Fill::Empty]).collect();
    let picture = floor(&laid, "", false, Paint::Fixed(theme));
    let picture =
        picture.replacen("<svg ", &format!("<svg y=\"{floor_top}\" width=\"{WIDTH}\" height=\"{floor_height}\" "), 1);
    let logo = mark(42, MarkPaint::Fixed(theme)).replacen("<svg ", &format!("<svg x=\"{LEFT}\" y=\"42\" "), 1);
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{WIDTH}\" height=\"{height:.0}\" font-family=\"{FAMILY}\">\
         <defs>{}</defs><rect width=\"100%\" height=\"100%\" fill=\"{}\"/>{logo}{out}\
         <rect y=\"{top}\" width=\"{WIDTH}\" height=\"{STRIP}\" fill=\"{}\"/>{days}{picture}{below}</svg>",
        defs(&fills, &[], Paint::Fixed(theme)),
        room.wall,
        room.band,
    )
}

/// The preview of a public page when its link is shared: 1.200 by 630 pixels, a headline of up to two lines above a
/// floor with sample money. It never shows an account.
pub fn link_preview(headline: &[&str], theme: Theme) -> Result<Vec<u8>, PictureError> {
    render(&preview_svg(headline, theme), 1.0)
}

fn preview_svg(headline: &[&str], theme: Theme) -> String {
    let room = room(theme);
    let account = crate::floor::sample();
    let laid = Floor::lay(&account, &Place { across: 8, min_along: 30, max_tiles: 240, ..Place::desktop(&account) });
    let fills: Vec<Fill> = laid.legend.iter().map(|s| s.fill).chain([Fill::Empty]).collect();
    let mut text = String::new();
    let ink = room.ink.to_string();
    write_text(&mut text, &Line { x: 112.0, y: 81.0, px: 34, weight: 700, fill: ink.clone(), text: "BlanceAI" });
    for (line, y) in headline.iter().zip([188.0, 266.0]) {
        write_text(&mut text, &Line { x: 57.0, y, px: 76, weight: 700, fill: ink.clone(), text: line });
    }
    let (columns, rows) = laid.size();
    let height = 1_200.0 * f64::from(rows) / f64::from(columns.max(1));
    let top = 630.0 - height;
    let picture = floor(&laid, "", false, Paint::Fixed(theme));
    let picture = picture.replacen("<svg ", &format!("<svg y=\"{top}\" width=\"1200\" height=\"{height}\" "), 1);
    let logo = mark(46, MarkPaint::Fixed(theme)).replacen("<svg ", "<svg x=\"56\" y=\"46\" ", 1);
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1200\" height=\"630\" font-family=\"{FAMILY}\"><defs>{}</defs>\
         <rect width=\"1200\" height=\"630\" fill=\"{}\"/>{logo}{text}{picture}</svg>",
        defs(&fills, &[], Paint::Fixed(theme)),
        room.wall,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::floor::sample;

    fn size(png: &[u8]) -> (u32, u32) {
        assert_eq!(png[..8], *b"\x89PNG\r\n\x1a\n");
        let read = |at: usize| u32::from_be_bytes([png[at], png[at + 1], png[at + 2], png[at + 3]]);
        (read(16), read(20))
    }

    #[test]
    fn pictures_have_their_size() {
        for theme in Theme::BOTH {
            let long = |key: KeyId| format!("a key with a very long name <{key}> & more, fifty letters");
            let (width, height) = size(&render(&balance_svg(&sample(), long, theme, Lang::Id), 0.25).unwrap());
            assert!(width == 300 && (200..275).contains(&height), "{height}");
            let preview = preview_svg(&["AI models", "paid in rupiah"], theme);
            assert_eq!(size(&render(&preview, 0.2).unwrap()), (240, 126));
        }
        assert_eq!(size(&render(&crate::mark::touch_icon(), 1.0).unwrap()), (180, 180));
        assert_eq!(size(&render(&crate::mark::favicon(), 1.0).unwrap()), (32, 32));
    }

    #[test]
    fn empty_accounts_have_a_picture_too() {
        let account = Account {
            spends: vec![],
            balance: blance_money::Micros::ZERO,
            held: blance_money::Micros::ZERO,
            ..sample()
        };
        assert_eq!(
            size(&render(&balance_svg(&account, |_| String::new(), Theme::Light, Lang::En), 0.25).unwrap()).0,
            300
        );
    }

    #[test]
    fn wrong_drawings_are_errors() {
        assert!(matches!(render("not a drawing", 1.0), Err(PictureError::Drawing(_))));
        assert!(matches!(render(&crate::mark::touch_icon(), 1_000.0), Err(PictureError::Size)));
    }

    #[test]
    fn names_are_cut() {
        assert_eq!(cut("staging", 26, 264.0), "staging");
        assert!(cut(&"m".repeat(50), 26, 264.0).ends_with('…'));
    }
}
