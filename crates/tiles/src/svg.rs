//! SVG for web pages and pictures.
//!
//! A page puts [`page_defs`] once into its body and [`stylesheet`] into its style sheet; everything else refers to
//! those by id. Nothing has a `style` attribute, so the pages keep their strict content security policy, and colours
//! are CSS custom properties, so a theme repaints every tile. Text is never part of a drawing: day names and amounts
//! come as data ([`crate::Label`], [`crate::Tick`]) and are set as HTML.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use crate::add::Adding;
use crate::colour::{self, Colour, Theme};
use crate::day::Day;
use crate::floor::{Floor, Label, When};
use crate::lay::{Rect, Way, outline};
use crate::motif::{Detail, Motif, other};
use crate::shape::{Shape, Tone, number};
use crate::slot::Fill;
use crate::strip::{Line, Strip};

/// How shapes get their colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paint {
    /// CSS classes, for pages.
    Classes,
    /// Fixed colours, for files that stand alone.
    Fixed(Theme),
}

const TONES: [(Tone, &str); 11] = [
    (Tone::Body, "body"),
    (Tone::Pale, "pale"),
    (Tone::Dark, "dark"),
    (Tone::Gold, "gold"),
    (Tone::GoldEdge, "gold-edge"),
    (Tone::Ink, "ink"),
    (Tone::Frame, "frame"),
    (Tone::Bed, "bed"),
    (Tone::BedLine, "bed-line"),
    (Tone::Stop, "stop"),
    (Tone::StopPale, "stop-pale"),
];
/// Fine lines between tiles: two each way for every figure, on whole pixels when a tile is 40 px.
const JOINTS: &str = "M0 .5H80M0 40.5H80M.5 0V80M40.5 0V80";

/// All CSS the drawings need: every colour once with its light and its dark value, tone classes, the blink of held money.
/// The page's `color-scheme` decides between the two, so a dark panel on a light page shows dark tiles.
pub fn stylesheet() -> String {
    let mut out = String::from(":root{");
    let mut colour = |name: &str, light: colour::Rgb, dark: colour::Rgb| {
        let _ = if light == dark {
            write!(out, "--{name}:{light};")
        } else {
            write!(out, "--{name}:light-dark({light},{dark});")
        };
    };
    for c in Colour::ALL {
        let (light, dark, name) = (c.swatch(Theme::Light), c.swatch(Theme::Dark), c.name());
        colour(&format!("{name}-body"), light.body, dark.body);
        colour(&format!("{name}-pale"), light.pale, dark.pale);
        colour(&format!("{name}-dark"), light.dark, dark.dark);
    }
    for (tone, name) in &TONES[3..] {
        let of = |theme| colour::tone(*tone, None, theme);
        colour(&format!("tile-{name}"), of(Theme::Light), of(Theme::Dark));
    }
    let (light, dark) = (colour::room(Theme::Light), colour::room(Theme::Dark));
    colour("tile-band", light.band, dark.band);
    colour("tile-on-band", light.on_band, dark.on_band);
    colour("tile-today", light.wall, dark.wall);
    colour("tile-on-today", light.ink, dark.ink);
    colour("gold-joint", colour::GOLD_JOINT, colour::GOLD_JOINT);
    out.push_str("}\n");
    for c in Colour::ALL {
        let n = c.name();
        let _ = write!(
            out,
            ".tile-{n}{{--tile-body:var(--{n}-body);--tile-pale:var(--{n}-pale);--tile-dark:var(--{n}-dark)}}"
        );
    }
    for (_, name) in TONES {
        let _ = write!(out, ".t-{name}{{fill:var(--tile-{name})}}");
    }
    out.push_str(
        "\n.tile-days{background:var(--tile-band)}.tile-days text{fill:var(--tile-on-band);dominant-baseline:central}\
         .tile-days line{stroke:var(--tile-on-band);stroke-opacity:.25;stroke-width:2}\
         .tile-days .is-future{fill:var(--tile-gold)}.tile-days rect{fill:var(--tile-today)}\
         .tile-days .is-today{fill:var(--tile-on-today)}\n\
         .t-joint{fill:none;stroke:var(--tile-ink);stroke-opacity:.2}\
         .t-gold-joint{fill:none;stroke:var(--gold-joint)}\
         .t-front{fill:none;stroke:var(--tile-ink);stroke-width:4}\
         .t-edge{fill:none;stroke:light-dark(var(--tile-dark),color-mix(in srgb,var(--tile-pale) 60%,transparent));\
         stroke-width:1.5;vector-effect:non-scaling-stroke}\
         .t-edge.is-gold{stroke:var(--tile-gold-edge)}.t-edge.is-held{stroke:var(--tile-frame);stroke-width:3}\
         .t-edge.is-bed{stroke:var(--tile-bed-line)}\
         .tile-defs{position:absolute}\n\
         @media(prefers-reduced-motion:no-preference){.tile-live{animation:tile-hold 1.2s steps(2,jump-none) infinite}}\
         @keyframes tile-hold{50%{opacity:.45}}\n",
    );
    out
}

/// The pattern id of a fill, for `fill="url(#…)"`.
pub fn pattern_id(fill: Fill) -> String {
    format!("tile-{}", fill.id())
}

/// The hidden element with everything the drawings of one page refer to. `fills` are the patterns on the page, `thin`
/// those of the line under its header.
pub fn page_defs(fills: &[Fill], thin: &[Fill]) -> String {
    format!(
        "<svg class=\"tile-defs\" width=\"0\" height=\"0\" aria-hidden=\"true\" focusable=\"false\"><defs>{}</defs></svg>",
        defs(fills, thin, Paint::Classes)
    )
}

/// The content of `<defs>`: each figure once, and one pattern per fill.
pub fn defs(fills: &[Fill], thin: &[Fill], paint: Paint) -> String {
    let mut out = String::new();
    let mut drawn = BTreeSet::new();
    for (fills, detail) in [(fills, Detail::Full), (thin, Detail::Small)] {
        for fill in fills.iter().copied().collect::<BTreeSet<_>>() {
            let figure = figure_id(fill, detail);
            if paint == Paint::Classes && drawn.insert(figure.clone()) {
                write_figure(&mut out, fill, detail, &figure);
            }
            let family = match fill.colour() {
                Some(colour) if paint == Paint::Classes => format!(" class=\"tile-{}\"", colour.name()),
                _ => String::new(),
            };
            let (suffix, scale) = match detail {
                Detail::Full => ("", ""),
                Detail::Small => ("-thin", " patternTransform=\"scale(.125)\""),
            };
            let _ = write!(
                out,
                "<pattern id=\"{}{suffix}\"{family} width=\"80\" height=\"80\" patternUnits=\"userSpaceOnUse\"{scale}>",
                pattern_id(fill)
            );
            match paint {
                Paint::Classes => {
                    let _ = write!(out, "<use href=\"#{figure}\"/>");
                }
                Paint::Fixed(_) => write_shapes(&mut out, &fill.figure(detail), fill.colour(), paint),
            }
            if detail == Detail::Full {
                write_joints(&mut out, fill, paint);
            }
            out.push_str("</pattern>");
        }
    }
    out
}

/// A key's sign: its figure of two by two tiles, `px` pixels wide. Even sizes are sharpest. The figure must be in
/// [`page_defs`] (as `thin` when `px` is under 24) unless the paint is fixed.
pub fn icon(fill: Fill, px: u32, paint: Paint) -> String {
    let detail = Detail::for_figure(px);
    let mut out = String::new();
    let family = match fill.colour() {
        Some(colour) if paint == Paint::Classes => format!(" tile-{}", colour.name()),
        _ => String::new(),
    };
    let _ = write!(
        out,
        "<svg{} class=\"tile-icon{family}\" width=\"{px}\" height=\"{px}\" viewBox=\"0 0 80 80\" aria-hidden=\"true\">",
        namespace(paint)
    );
    write_icon(&mut out, fill, detail, px, paint);
    out.push_str("</svg>");
    out
}

/// The inside of an icon, for drawings that hold several.
pub(crate) fn write_icon(out: &mut String, fill: Fill, detail: Detail, px: u32, paint: Paint) {
    match paint {
        Paint::Classes => {
            let edge = match edge_tone(fill) {
                Tone::GoldEdge => " is-gold",
                Tone::BedLine => " is-bed",
                _ => "",
            };
            let figure = figure_id(fill, detail);
            let _ = write!(out, "<use href=\"#{figure}\"/><path class=\"t-edge{edge}\" d=\"M0 0H80V80H0z\"/>");
        }
        Paint::Fixed(theme) => {
            write_shapes(out, &fill.figure(detail), fill.colour(), paint);
            let width = number(160.0 / f64::from(px.max(1)));
            let colour = colour::tone(edge_tone(fill), fill.colour(), theme);
            let _ =
                write!(out, "<path fill=\"none\" stroke=\"{colour}\" stroke-width=\"{width}\" d=\"M0 0H80V80H0z\"/>");
        }
    }
}

/// The line around an icon: a key's own deep tone, and for gold a dark edge, because gold on a light wall has none.
const fn edge_tone(fill: Fill) -> Tone {
    match fill {
        Fill::Gold | Fill::Loose | Fill::Held => Tone::GoldEdge,
        Fill::Empty => Tone::BedLine,
        Fill::Stopped => Tone::Stop,
        _ => Tone::Dark,
    }
}

/// The floor. `title` is the sentence for people who cannot see it. Every run is one path with its day
/// (`2026-12-19` or `before`) and the id of its pattern (never the id of a key), so the page can highlight it; held money blinks through the class `tile-live` while `running`.
pub fn floor(floor: &Floor, title: &str, running: bool, paint: Paint) -> String {
    let mut out = open(floor.size(), "tile-floor", title, paint);
    // On a page the door is a link of its own; a picture shows bare floor instead.
    let door = floor.door.filter(|_| paint == Paint::Classes);
    let bare = floor.bare.rects.iter().filter(|r| !door.is_some_and(|d| inside(**r, d)));
    write_area(&mut out, paint, Fill::Empty, &bare.copied().collect::<Vec<_>>(), "");
    for run in &floor.runs {
        let day = run.day.map_or_else(|| "before".to_owned(), Day::iso);
        let marks = match paint {
            Paint::Classes => format!(" data-day=\"{day}\" data-key=\"{}\"", run.fill.id()),
            Paint::Fixed(_) => String::new(),
        };
        write_area(&mut out, paint, run.fill, &run.area.rects, &marks);
    }
    write_area(&mut out, paint, Fill::Gold, &floor.free.rects, "");
    let live = if running && paint == Paint::Classes { " class=\"tile-live\"" } else { "" };
    write_area(&mut out, paint, Fill::Held, &floor.held.rects, live);
    write_front(&mut out, &[&floor.held.rects[..], &floor.free.rects[..]].concat(), paint);
    out.push_str("</svg>");
    out
}

/// The pattern a fill has in a strip: held money is flat gold there, and one frame goes around it.
pub fn strip_fill(fill: Fill) -> Fill {
    if fill == Fill::Held { Fill::Gold } else { fill }
}

/// A cap strip, runner, request, daily columns or the operator's month. [`strip_fill`] says which patterns it needs.
pub fn strip(strip: &Strip, title: &str, paint: Paint) -> String {
    let mut out = open(strip.size(), "tile-strip", title, paint);
    for part in &strip.parts {
        let rects = &part.area.rects;
        match part.fill {
            // A quarter of a figure says nothing: a few tiles have the plain colour of their key.
            Fill::Key(_) | Fill::Other if part.area.tiles < 4 => write_flat(&mut out, part.fill, rects, paint),
            fill => write_area(&mut out, paint, strip_fill(fill), rects, ""),
        }
        write_run(&mut out, part.fill, rects, paint);
    }
    let gold = strip.parts.iter().filter(|p| p.fill == Fill::Gold);
    write_front(&mut out, &gold.flat_map(|p| p.area.rects.iter().copied()).collect::<Vec<_>>(), paint);
    // Held money comes last: its frame lies over everything beside it.
    for part in strip.parts.iter().filter(|p| p.fill == Fill::Held) {
        let line = match paint {
            Paint::Classes => " class=\"t-edge is-held\"".to_owned(),
            Paint::Fixed(theme) => {
                format!(" fill=\"none\" stroke=\"{}\" stroke-width=\"6\"", colour::tone(Tone::Frame, None, theme))
            }
        };
        let _ = write!(out, "<path{line} d=\"{}\"/>", outline_path(&part.area.rects));
    }
    if let Some(cut) = strip.broken {
        write_teeth(&mut out, strip, (cut.at, 1), paint);
        write_teeth(&mut out, strip, (cut.at + cut.columns, -1), paint);
    }
    out.push_str("</svg>");
    out
}

/// A torn edge: one tooth per row, in the pattern of the tile it belongs to. `edge` is the column line and the
/// direction the teeth point to.
fn write_teeth(out: &mut String, strip: &Strip, edge: (u32, i32), paint: Paint) {
    let (column, way) = edge;
    let tile = if way > 0 { column.saturating_sub(1) } else { column };
    let (x, tip) = (f64::from(column * 40), f64::from(way) * 18.0);
    let mut line = String::new();
    for row in 0..strip.across {
        let y = row * 40;
        // The tooth starts a little inside, over the ink line that closes the gold there.
        let back = number(x - f64::from(way) * 3.0);
        let owner = strip
            .parts
            .iter()
            .find(|p| p.area.rects.iter().any(|r| (r.x..r.x + r.w).contains(&tile) && (r.y..r.y + r.h).contains(&row)));
        if let Some(part) = owner {
            let points = format!("M{back} {y}L{} {}L{back} {}z", number(x + tip), y + 20, y + 40);
            let _ = write!(out, "<path fill=\"url(#{})\" d=\"{points}\"/>", pattern_id(strip_fill(part.fill)));
        }
        let start = if row == 0 { format!("M{} 0", number(x)) } else { String::new() };
        let _ = write!(line, "{start}L{} {}L{} {}", number(x + tip), y + 20, number(x), y + 40);
    }
    let _ = write!(out, "<path{} d=\"{line}\"/>", line_paint(paint));
}

/// Gold that is there and loose tiles that a payment would add.
pub fn adding(adding: &Adding, title: &str, paint: Paint) -> String {
    let mut out = open(adding.size(), "tile-floor", title, paint);
    write_area(&mut out, paint, Fill::Empty, &adding.bare.rects, "");
    write_area(&mut out, paint, Fill::Gold, &adding.now.rects, "");
    write_area(&mut out, paint, Fill::Loose, &adding.added.rects, "");
    write_front(&mut out, &adding.now.rects, paint);
    out.push_str("</svg>");
    out
}

/// The thin line under a page header, `height` pixels high and as wide as its container.
pub fn line(line: &Line, title: &str) -> String {
    let mut out =
        format!("<svg class=\"tile-line\" width=\"100%\" height=\"10\" role=\"img\" aria-label=\"{}\">", escape(title));
    for (fill, start, end) in &line.parts {
        let _ = write!(
            out,
            "<rect x=\"{}%\" width=\"{}%\" height=\"10\" fill=\"url(#{}-thin)\"/>",
            number(start * 100.0),
            number((end - start) * 100.0),
            pattern_id(*fill)
        );
    }
    out.push_str("</svg>");
    out
}

/// The day strip of a floor, on top of a wide one or at the left of a tall one. It has no view box: positions are
/// percentages and the names keep the type size of the page, however wide the floor is. The page sets the strip's
/// size; the names are hidden from screen readers, because the table beside the floor says the same.
pub fn day_strip(labels: &[Label], way: Way) -> String {
    let mut out = String::from("<svg class=\"tile-days\" width=\"100%\" height=\"100%\" aria-hidden=\"true\">");
    for (i, label) in labels.iter().enumerate() {
        let start = number(label.start * 100.0);
        let class = match label.when {
            When::Today => " class=\"is-today\"",
            When::Future => " class=\"is-future\"",
            When::Before | When::Past => "",
        };
        if label.when == When::Today {
            let size = number((label.end - label.start) * 100.0);
            let _ = match way {
                Way::Columns => write!(out, "<rect x=\"{start}%\" width=\"{size}%\" height=\"100%\"/>"),
                Way::Rows => write!(out, "<rect y=\"{start}%\" width=\"100%\" height=\"{size}%\"/>"),
            };
        } else if i > 0 {
            let _ = match way {
                Way::Columns => write!(out, "<line x1=\"{start}%\" x2=\"{start}%\" y2=\"100%\"/>"),
                Way::Rows => write!(out, "<line y1=\"{start}%\" y2=\"{start}%\" x2=\"100%\"/>"),
            };
        }
        if !label.text.is_empty() {
            let _ = match way {
                Way::Columns => {
                    write!(out, "<text{class} x=\"{start}%\" y=\"50%\" dx=\"8\">{}</text>", escape(&label.text))
                }
                Way::Rows => {
                    write!(out, "<text{class} x=\"8\" y=\"{start}%\" dy=\"12\">{}</text>", escape(&label.short))
                }
            };
        }
    }
    out.push_str("</svg>");
    out
}

/// Text for an XML attribute or element.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            // Control characters are not allowed in XML at all.
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

fn namespace(paint: Paint) -> &'static str {
    if paint == Paint::Classes { "" } else { " xmlns=\"http://www.w3.org/2000/svg\"" }
}

fn open((w, h): (u32, u32), class: &str, title: &str, paint: Paint) -> String {
    format!(
        "<svg{} class=\"{class}\" viewBox=\"0 0 {} {}\" role=\"img\" aria-label=\"{}\">",
        namespace(paint),
        w * 40,
        h * 40,
        escape(title)
    )
}

fn inside(r: Rect, door: Rect) -> bool {
    r.x >= door.x && r.y >= door.y && r.x + r.w <= door.x + door.w && r.y + r.h <= door.y + door.h
}

pub(crate) fn rects_path(rects: &[Rect]) -> String {
    let mut d = String::new();
    for r in rects {
        let (w, h) = (r.w * 40, r.h * 40);
        let _ = write!(d, "M{} {}h{w}v{h}h-{w}z", r.x * 40, r.y * 40);
    }
    d
}

fn write_area(out: &mut String, paint: Paint, fill: Fill, rects: &[Rect], marks: &str) {
    if !rects.is_empty() {
        if let (Paint::Fixed(theme), Some(ground)) = (paint, fill.figure(Detail::Small).first()) {
            // Painters without a browser leave hairlines between repeats of a pattern; the ground closes them.
            let colour = colour::tone(ground.tone, fill.colour(), theme);
            let _ = write!(out, "<path fill=\"{colour}\" d=\"{}\"/>", rects_path(rects));
        }
        let _ = write!(out, "<path{marks} fill=\"url(#{})\" d=\"{}\"/>", pattern_id(fill), rects_path(rects));
    }
}

fn line_paint(paint: Paint) -> String {
    match paint {
        Paint::Classes => " class=\"t-front\"".to_owned(),
        Paint::Fixed(theme) => {
            format!(" fill=\"none\" stroke=\"{}\" stroke-width=\"4\"", colour::tone(Tone::Ink, None, theme))
        }
    }
}

fn outline_path(rects: &[Rect]) -> String {
    let mut d = String::new();
    for corners in outline(rects) {
        for (i, (x, y)) in corners.into_iter().enumerate() {
            let _ = write!(d, "{}{} {}", if i == 0 { 'M' } else { 'L' }, x * 40, y * 40);
        }
        d.push('z');
    }
    d
}

/// The line around a run of patterned tiles in a strip. Without it the pale corners of a figure melt into the slab.
fn write_run(out: &mut String, fill: Fill, rects: &[Rect], paint: Paint) {
    let Some(family) = fill.colour().filter(|_| !rects.is_empty()) else { return };
    let line = match paint {
        Paint::Classes => format!("class=\"t-edge tile-{}\"", family.name()),
        Paint::Fixed(theme) => {
            format!("fill=\"none\" stroke=\"{}\" stroke-width=\"3\"", colour::tone(Tone::Dark, fill.colour(), theme))
        }
    };
    let _ = write!(out, "<path {line} d=\"{}\"/>", outline_path(rects));
}

fn write_flat(out: &mut String, fill: Fill, rects: &[Rect], paint: Paint) {
    let Some(family) = fill.colour().filter(|_| !rects.is_empty()) else { return };
    let colour = match paint {
        Paint::Classes => format!("class=\"t-body tile-{}\"", family.name()),
        Paint::Fixed(theme) => format!("fill=\"{}\"", colour::tone(Tone::Body, fill.colour(), theme)),
    };
    let _ = write!(out, "<path {colour} d=\"{}\"/>", rects_path(rects));
}

/// The ink line around money that is left: gold always has a dark edge.
fn write_front(out: &mut String, rects: &[Rect], paint: Paint) {
    let d = outline_path(rects);
    if !d.is_empty() {
        let _ = write!(out, "<path{} d=\"{d}\"/>", line_paint(paint));
    }
}

fn write_shapes(out: &mut String, shapes: &[Shape], colour: Option<Colour>, paint: Paint) {
    for shape in shapes {
        let tone = match paint {
            Paint::Classes => {
                let name = TONES.iter().find(|t| t.0 == shape.tone).map_or("body", |t| t.1);
                format!("class=\"t-{name}\"")
            }
            Paint::Fixed(theme) => format!("fill=\"{}\"", colour::tone(shape.tone, colour, theme)),
        };
        let _ = write!(out, "<path {tone} d=\"{}\"/>", shape.path_data());
    }
}

fn write_joints(out: &mut String, fill: Fill, paint: Paint) {
    let gold = fill == Fill::Gold;
    if !gold && !matches!(fill, Fill::Key(_) | Fill::Other) {
        return;
    }
    let line = match paint {
        Paint::Classes => format!("class=\"{}\"", if gold { "t-gold-joint" } else { "t-joint" }),
        Paint::Fixed(_) if gold => format!("fill=\"none\" stroke=\"{}\"", colour::GOLD_JOINT),
        Paint::Fixed(theme) => {
            format!("fill=\"none\" stroke=\"{}\" stroke-opacity=\".2\"", colour::tone(Tone::Ink, None, theme))
        }
    };
    let _ = write!(out, "<path {line} d=\"{JOINTS}\"/>");
}

fn figure_id(fill: Fill, detail: Detail) -> String {
    let name = match fill {
        Fill::Key(slot) => slot.motif().name().to_owned(),
        fill => fill.id(),
    };
    format!("figure-{name}{}", if detail == Detail::Small { "-small" } else { "" })
}

/// A figure drawn from one tile and three turned copies of it.
fn write_figure(out: &mut String, fill: Fill, detail: Detail, id: &str) {
    let turned = match fill {
        Fill::Key(slot) => Some((slot.motif().tile(detail), slot.motif().turns())),
        Fill::Other => Some((other(detail), Motif::Ring.turns())),
        _ => None,
    };
    let _ = write!(out, "<g id=\"{id}\">");
    if let Some((tile, turns)) = turned {
        // The tile at the top left is written as it lies there; the others are turned from that.
        let first = turns[0];
        let tile: Vec<Shape> = tile.iter().map(|shape| shape.turned(first, 0.0, 0.0)).collect();
        let turns = turns.map(|turn| (turn + 4 - first) % 4);
        out.push_str("<path class=\"t-body\" d=\"M0 0H80V80H0z\"/>");
        let _ = write!(out, "<g id=\"{id}-tile\">");
        write_shapes(out, &tile, None, Paint::Classes);
        out.push_str("</g>");
        for (turn, (x, y)) in turns.into_iter().zip([(0, 0), (40, 0), (0, 40), (40, 40)]) {
            match (turn, x, y) {
                (0, 0, 0) => {}
                (0, ..) => {
                    let _ = write!(out, "<use href=\"#{id}-tile\" x=\"{x}\" y=\"{y}\"/>");
                }
                _ => {
                    let angle = u32::from(turn) * 90;
                    let _ =
                        write!(out, "<use href=\"#{id}-tile\" transform=\"translate({x} {y})rotate({angle} 20 20)\"/>");
                }
            }
        }
    } else {
        write_shapes(out, &fill.figure(detail), None, Paint::Classes);
    }
    out.push_str("</g>");
}

#[cfg(test)]
#[path = "svg_tests.rs"]
mod tests;
