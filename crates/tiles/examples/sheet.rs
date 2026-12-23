//! Draws the contact sheet: every motif in every colour, the states, four sizes, floors and strips, in both themes.
//! `cargo run -p blance-tiles --features png --example sheet -- <folder>`

use std::fmt::Write as _;
use std::path::Path;

use blance_money::Micros;
use blance_tiles::svg::{self, Paint};
use blance_tiles::{
    Account, Adding, Cap, Colour, Day, Fill, Floor, Lang, Month, Place, Scale, Slot, Spend, Theme, colour, mark, png,
    request, runner,
};

const NAMES: [&str; 6] =
    ["production-backend", "batch-import", "staging", "mobile-app-test", "my-app", "analytics-worker"];

fn sample() -> Account {
    let today = Day::from_ymd(2026, 12, 23);
    let days: [&[(i64, i64)]; 7] = [
        &[(1, 14_100), (3, 3_400), (4, 1_741)],
        &[(1, 24_600), (3, 4_103), (4, 2_400)],
        &[(1, 6_900)],
        &[(1, 4_120)],
        &[(1, 27_100), (2, 26_049), (3, 3_400)],
        &[(1, 24_900), (2, 22_851), (3, 1_849)],
        &[(1, 18_200), (3, 2_491)],
    ];
    let mut spends = Vec::new();
    for (parts, ago) in days.iter().zip(-6..) {
        for &(key, amount) in *parts {
            let slot = Slot(u32::try_from(key - 1).unwrap_or(0));
            spends.push(Spend { key, slot, day: today.plus(ago), amount: Micros::rupiah(amount) });
        }
    }
    Account {
        today,
        from: today.plus(-6),
        spends,
        balance: Micros::rupiah(202_268),
        held: Micros::rupiah(2_880),
        pace: Some(Micros::rupiah(26_886)),
    }
}

struct Sheet {
    out: String,
    paint: Paint,
    ink: String,
}

impl Sheet {
    fn put(&mut self, drawing: &str, x: f64, y: f64, w: f64, h: f64) {
        let place = format!("<svg x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\" ");
        // Icons bring their own size; the outer one wins.
        let head = drawing.find('>').map_or(drawing, |end| &drawing[..end]);
        let cleaned = head
            .split(' ')
            .filter(|a| !a.starts_with("width=") && !a.starts_with("height="))
            .collect::<Vec<_>>()
            .join(" ");
        let rest = &drawing[head.len()..];
        self.out.push_str(&format!("{cleaned}{rest}").replacen("<svg ", &place, 1));
    }
    fn text(&mut self, x: f64, y: f64, px: u32, text: &str) {
        let _ = write!(
            self.out,
            "<text x=\"{x}\" y=\"{y}\" font-size=\"{px}\" font-weight=\"500\" fill=\"{}\">{}</text>",
            self.ink,
            svg::escape(text)
        );
    }
    fn area(&mut self, fill: Fill, x: f64, y: f64, w: u32, h: u32, scale: f64) {
        let _ = write!(
            self.out,
            "<g transform=\"translate({x} {y})scale({scale})\"><path fill=\"url(#{})\" d=\"M0 0h{w}v{h}h-{w}z\"/></g>",
            svg::pattern_id(fill)
        );
    }
    fn icon(&mut self, fill: Fill, x: f64, y: f64, px: u32) {
        let drawing = svg::icon(fill, px, self.paint);
        self.put(&drawing, x, y, f64::from(px), f64::from(px));
    }
}

fn panel(theme: Theme) -> (String, f64) {
    let room = colour::room(theme);
    let mut s = Sheet { out: String::new(), paint: Paint::Fixed(theme), ink: room.ink.to_string() };
    let states = [
        (Fill::Other, "other"),
        (Fill::Gold, "gold"),
        (Fill::Held, "held"),
        (Fill::Stopped, "stopped"),
        (Fill::Empty, "empty"),
        (Fill::Loose, "loose"),
        (Fill::Cost, "cost"),
        (Fill::Fee, "fee"),
        (Fill::Refund, "refund"),
    ];
    // Every motif in every colour.
    let mut y = 30.0;
    for (row, motif) in blance_tiles::Motif::ALL.into_iter().enumerate() {
        s.text(30.0, y + 84.0, 20, motif.name());
        for (column, colour) in Colour::KEYS.into_iter().enumerate() {
            let slot =
                (0..Slot::PAIRS).map(Slot).find(|n| n.motif() == motif && n.colour() == colour).unwrap_or_default();
            let x = 130.0 + 224.0 * f64::from(u32::try_from(column).unwrap_or(0));
            s.area(Fill::Key(slot), x, y, 240, 160, 0.875);
        }
        let _ = row;
        y += 152.0;
    }
    // States and four sizes.
    y += 10.0;
    for (i, (fill, name)) in states.into_iter().enumerate() {
        let x = 30.0 + 160.0 * f64::from(u32::try_from(i).unwrap_or(0));
        s.area(fill, x, y, 160, 160, 0.875);
        s.text(x, y + 164.0, 20, name);
    }
    y += 200.0;
    for n in 0..10u32 {
        let x = 30.0 + 146.0 * f64::from(n);
        s.icon(Fill::Key(Slot(n)), x, y, 140);
        s.icon(Fill::Key(Slot(n)), x, y + 150.0, 40);
        s.icon(Fill::Key(Slot(n)), x + 50.0, y + 150.0, 26);
        s.icon(Fill::Key(Slot(n)), x + 86.0, y + 150.0, 14);
    }
    y += 200.0;
    for (i, (fill, _)) in states.into_iter().enumerate() {
        let x = 30.0 + 146.0 * f64::from(u32::try_from(i).unwrap_or(0));
        s.icon(fill, x, y, 40);
        s.icon(fill, x + 50.0, y, 26);
        s.icon(fill, x + 86.0, y, 14);
    }
    y += 70.0;
    // Strips on one scale, with a broken one.
    let rp = Micros::rupiah;
    let caps = [
        (407_500, 297_964, 2_480),
        (163_000, 0, 0),
        (48_900, 48_900, 0),
        (32_600, 28_851, 400),
        (50_000_000, 210_000, 0),
    ];
    let amounts: Vec<Micros> = caps.iter().map(|c| rp(c.0)).chain([rp(202_268)]).collect();
    let scale = Scale::new(&amounts, 4, 48);
    s.put(&svg::strip(&scale.credit(rp(202_268), rp(2_880)), "", false, s.paint), 30.0, y, 960.0, 80.0);
    for (i, (cap, spent, held)) in caps.into_iter().enumerate() {
        let i = u32::try_from(i).unwrap_or(0);
        let strip = scale.cap(
            &Cap { cap: rp(cap), spent: rp(spent), held: rp(held) },
            Fill::Key(Slot([0, 5, 1, 2, 4][usize::try_from(i).unwrap_or(0)])),
        );
        s.put(&svg::strip(&strip, "", false, s.paint), 30.0, y + 96.0 * f64::from(i + 1), 960.0, 80.0);
    }
    let tall = runner(&Cap { cap: rp(407_500), spent: rp(297_964), held: rp(2_480) }, Fill::Key(Slot(0)), 16, 416);
    s.put(&svg::strip(&tall, "", false, s.paint), 1_040.0, y, 352.0, 572.0);
    y += 600.0;
    for (i, (used, settled)) in [(0, false), (185, false), (453, true)].into_iter().enumerate() {
        let strip = request(rp(1_240), rp(used), settled, Fill::Key(Slot(0)), rp(1_240));
        s.put(
            &svg::strip(&strip, "", false, s.paint),
            30.0 + 460.0 * f64::from(u32::try_from(i).unwrap_or(0)),
            y,
            440.0,
            55.0,
        );
    }
    y += 80.0;
    let month = Month { spent: rp(9_480_000), provider_cost: rp(6_120_000), fees: rp(341_000), refunds: rp(60_000) };
    s.put(&svg::strip(&month.lay(8, 240), "", false, s.paint), 30.0, y, 720.0, 240.0);
    if let Ok(more) = Adding::lay(&sample(), rp(100_000), &Place::money(10)) {
        s.put(&svg::adding(&more, "", s.paint), 780.0, y, 680.0, 200.0);
    }
    y += 270.0;
    for (i, px) in [160u32, 64, 32, 20].into_iter().enumerate() {
        let x = 30.0 + 190.0 * f64::from(u32::try_from(i).unwrap_or(0));
        s.put(&mark::mark(px, mark::MarkPaint::Fixed(theme)), x, y, f64::from(px), f64::from(px));
    }
    s.put(&mark::favicon(), 800.0, y, 160.0, 160.0);
    s.put(&mark::favicon(), 990.0, y, 32.0, 32.0);
    s.put(&mark::favicon(), 1_040.0, y, 16.0, 16.0);
    s.put(&mark::touch_icon(), 1_100.0, y, 180.0, 180.0);
    y += 210.0;
    let _ = write!(s.out, "");
    let fills: Vec<Fill> = (0..60).map(|n| Fill::Key(Slot(n))).chain(states.map(|f| f.0)).collect();
    let panel = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1500\" height=\"{y}\" font-family=\"Familjen Grotesk\"><defs>{}</defs><rect width=\"1500\" height=\"{y}\" fill=\"{}\"/>{}</svg>",
        svg::defs(&fills, &[], s.paint),
        room.wall,
        s.out
    );
    (panel, y)
}

/// The page output in a real page: classes instead of fixed colours, so both themes come from one drawing.
fn page() -> String {
    let account = sample();
    let (wide, tall) = (Floor::lay(&account, &Place::desktop(&account)), Floor::lay(&account, &Place::phone()));
    let keys: Vec<Fill> = wide.legend.iter().map(|s| s.fill).chain([Fill::Empty, Fill::Other, Fill::Loose]).collect();
    let icons: String =
        keys.iter().map(|f| svg::icon(*f, 40, Paint::Classes) + &svg::icon(*f, 14, Paint::Classes)).collect();
    let half = |theme: &str| {
        format!(
            "<section class=\"{theme}\">{}<h1>{} Rp 202.268</h1><div class=strip>{}</div>{}<p>{icons}</p>\
             <div class=phone><div class=days>{}</div>{}</div></section>",
            svg::line(&blance_tiles::Line::new(&account), ""),
            mark::mark(40, mark::MarkPaint::Classes),
            svg::day_strip(&wide.labels, wide.way),
            svg::floor(&wide, "", true, Paint::Classes),
            svg::day_strip(&tall.labels, tall.way),
            svg::floor(&tall, "", true, Paint::Classes),
        )
    };
    format!(
        "<!doctype html><meta charset=utf-8><style>{}body{{margin:0;font:600 15px sans-serif;background:var(--tile-today);\
         color:var(--tile-on-today)}}h1{{font-size:64px;margin:16px 48px}}.tile-line,.tile-floor{{display:block}}\
         .strip{{height:44px}}.phone{{width:390px;display:grid;grid-template-columns:62px 1fr;font-size:13px}}\
         p svg{{margin-left:12px}}.mark-ink{{fill:var(--tile-on-today)}}.mark-gold{{fill:var(--tile-gold)}}</style>{}{}",
        svg::stylesheet(),
        svg::page_defs(&keys, &keys),
        half("page"),
    )
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let folder = std::env::args().nth(1).unwrap_or_else(|| ".".to_owned());
    let folder = Path::new(&folder);
    let write = |name: &str, bytes: Vec<u8>| std::fs::write(folder.join(name), bytes);
    write("tiles-page.html", page().into_bytes())?;
    let account = sample();
    let name = |key: i64| usize::try_from(key - 1).ok().and_then(|i| NAMES.get(i)).copied().unwrap_or("key").to_owned();
    for (theme, word, lang) in [(Theme::Light, "light", Lang::En), (Theme::Dark, "dark", Lang::Id)] {
        write(&format!("tiles-{word}.png"), png::render(&panel(theme).0, 1.0)?)?;
        write(&format!("tiles-balance-{word}.png"), png::balance(&account, name, theme, lang)?)?;
        write(
            &format!("tiles-preview-{word}.png"),
            png::link_preview(&["Every AI model,", "paid in rupiah."], theme)?,
        )?;
        let phone = Floor::lay(&account, &Place::phone());
        let fills: Vec<Fill> = phone.legend.iter().map(|s| s.fill).chain([Fill::Empty]).collect();
        let drawing = svg::floor(&phone, "", false, Paint::Fixed(theme));
        let drawing =
            drawing.replacen("\">", &format!("\"><defs>{}</defs>", svg::defs(&fills, &[], Paint::Fixed(theme))), 1);
        write(&format!("tiles-phone-{word}.png"), png::render(&drawing, 0.6)?)?;
    }
    Ok(())
}
