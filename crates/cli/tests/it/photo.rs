//! A picture of a terminal: its cells as a drawing, photographed by a real browser.

use std::fmt::Write as _;

use blance_testkit::{Browser, Look};
use blance_tiles::colour::Theme;

use crate::common::{Stand, text};

const WIDE: u32 = 10;
const HIGH: u32 = 20;

/// The colours of a usual terminal: ground and text.
const fn ground(theme: Theme) -> (&'static str, &'static str) {
    match theme {
        Theme::Dark => ("#14161b", "#d8dce4"),
        Theme::Light => ("#fbfbfa", "#24272e"),
    }
}

fn colour(colour: vt100::Color, usual: &str) -> String {
    match colour {
        vt100::Color::Default => usual.to_owned(),
        vt100::Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
        vt100::Color::Idx(n) if n >= 232 => {
            let v = 8 + (u32::from(n) - 232) * 10;
            format!("#{v:02x}{v:02x}{v:02x}")
        }
        vt100::Color::Idx(n) if n >= 16 => {
            let step = |v: u8| if v == 0 { 0 } else { 55 + u32::from(v) * 40 };
            let n = n - 16;
            format!("#{:02x}{:02x}{:02x}", step(n / 36), step(n / 6 % 6), step(n % 6))
        }
        vt100::Color::Idx(_) => usual.to_owned(),
    }
}

/// The screen as SVG. Blocks are drawn as areas, because fonts leave gaps between them.
pub fn drawing(screen: &vt100::Screen, rows: u16, theme: Theme) -> String {
    let columns = u16::from(screen.size().1);
    let (paper, usual) = ground(theme);
    let (width, height) = (u32::from(columns) * WIDE + 24, u32::from(rows) * HIGH + 24);
    let mut out = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='{width}' height='{height}' \
         font-family='DejaVu Sans Mono, Liberation Mono, monospace' font-size='16'><rect width='100%' height='100%' fill='{paper}'/>"
    );
    for (row, column) in (0..rows).flat_map(|row| (0..columns).map(move |column| (row, column))) {
        let Some(cell) = screen.cell(row, column) else { continue };
        let (x, y) = (u32::from(column) * WIDE + 12, u32::from(row) * HIGH + 12);
        let (mut fore, mut back) = (colour(cell.fgcolor(), usual), colour(cell.bgcolor(), paper));
        if cell.inverse() {
            std::mem::swap(&mut fore, &mut back);
        }
        let mut area = |x: u32, y: u32, w: u32, h: u32, fill: &str| {
            let _ = write!(
                out,
                "<rect x='{x}' y='{y}' width='{w}' height='{h}' fill='{fill}' shape-rendering='crispEdges'/>"
            );
        };
        if back != paper {
            area(x, y, WIDE, HIGH, &back);
        }
        let dim = if cell.dim() { " opacity='0.62'" } else { "" };
        match cell.contents() {
            "" | " " => {}
            "▀" => area(x, y, WIDE, HIGH / 2, &fore),
            "▄" => area(x, y + HIGH / 2, WIDE, HIGH / 2, &fore),
            "█" => area(x, y, WIDE, HIGH, &fore),
            "▌" => area(x, y, WIDE / 2, HIGH, &fore),
            part if "▏▎▍▋▊▉".contains(part) => {
                let eighths = u32::from('█') + 8 - u32::from(part.chars().next().unwrap());
                area(x, y, (WIDE * eighths).div_ceil(8), HIGH, &fore);
            }
            letters => {
                let letters = letters.replace('&', "&amp;").replace('<', "&lt;");
                let bold = if cell.bold() { " font-weight='bold'" } else { "" };
                let italic = if cell.italic() { " font-style='italic'" } else { "" };
                let under = if cell.underline() { " text-decoration='underline'" } else { "" };
                let y = y + 15;
                let _ = write!(out, "<text x='{x}' y='{y}' fill='{fore}'{bold}{italic}{under}{dim}>{letters}</text>");
            }
        }
    }
    out.push_str("</svg>");
    out
}

/// What was written to a terminal, as a screen that ends with its last line.
pub fn screen(written: &str, width: usize) -> (vt100::Parser, u16) {
    let mut parser = vt100::Parser::new(200.try_into().unwrap(), u16::try_from(width).unwrap().try_into().unwrap(), 0);
    parser.process(written.replace('\n', "\r\n").as_bytes());
    let columns = u16::try_from(width).unwrap();
    let used = parser.screen().rows(0, columns).collect::<Vec<_>>();
    let rows = u16::try_from(used.iter().rposition(|row| !row.trim().is_empty()).unwrap_or(0) + 1).unwrap();
    (parser, rows)
}

/// Photographs drawings and writes them as PNG files.
pub async fn photograph(stand: &Stand, pictures: Vec<(String, String)>) {
    let folder = std::env::var("BLANCE_LOOK").expect("BLANCE_LOOK names the folder for the pictures");
    std::fs::create_dir_all(&folder).unwrap();
    let browser = Browser::start().await.expect("a browser");
    for (name, svg) in pictures {
        let size = |field: &str| -> u32 {
            let from = svg.find(field).unwrap() + field.len();
            svg[from..].split('\'').next().unwrap().parse().unwrap()
        };
        let look = Look::size(size("width='"), size("height='"));
        let page = format!("<!doctype html><meta charset=utf-8><body style='margin:0'>{svg}</body>");
        stand.on("GET /photo", move |_| text(200, "text/html; charset=utf-8", page.clone()));
        let shown = browser.page(look).await;
        shown.goto(&format!("http://localhost:{}/photo", stand.port)).await;
        std::fs::write(format!("{folder}/{name}.png"), shown.screenshot().await).unwrap();
        shown.close().await;
    }
}
