//! Money drawn as tiles, for templates. Geometry and patterns come from `blance-tiles`; this file turns the facts of a
//! page into drawings and gives the numbers that HTML text beside or on a drawing needs.
//!
//! Nothing here writes a `style`: positions leave as attributes (`width="47.5%"` on an empty SVG that pushes text aside).
#![expect(clippy::needless_pass_by_value, reason = "the template engine hands over values")]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use blance_money::{Micros, text};
use blance_shapes::Floor as FloorFacts;
use blance_tiles::svg::{self, Paint};
use blance_tiles::{
    Account, Adding, Area, Breakpoint, Cap, Day, Fill, Floor, Forecast, HeroLayout, LabelRule, Lang, Line, Month, Part,
    Place, Rect, Scale, Share, Slot, Spend, Strip, Way, hero, lay,
};
use minijinja::value::{Enumerator, Kwargs, Object, Serde, Value, from_args};
use minijinja::{Environment, Error, ErrorKind, State, context};
use serde::Deserialize;

use crate::dates::keep_dates;
use crate::error::wrong;
use crate::filters::nb;

/// The page width that sizes on gold are counted for. They scale with the floor, so they hold at every width.
const PAGE: f64 = 1_360.0;

pub(crate) fn register(env: &mut Environment<'static>) {
    env.add_function("tile", tile);
    env.add_function("home_floor", home_floor);
    env.add_function("credit_line", credit_line);
    env.add_function("cap_scale", cap_scale);
    env.add_function("runner", runner);
    env.add_function("request_strip", request_strip);
    env.add_function("day_columns", day_columns);
    env.add_function("adding", adding);
    env.add_function("gold", gold);
    env.add_function("bare_floor", bare_floor);
    env.add_function("arrived", arrived);
    env.add_function("month_floor", month_floor);
    env.add_function("share_strip", share_strip);
    env.add_function("split_bar", split_bar);
    env.add_function("gold_bar", gold_bar);
    env.add_function("letter", |slot: u32| Slot(slot).letter().to_string());
    env.add_function("mark", |px: u32| safe(blance_tiles::mark::mark(px, blance_tiles::mark::MarkPaint::Classes)));
    env.add_filter("size_class", |amount: i64| size_class(&text::rupiah(Micros::new(amount))));
}

/// The patterns that the drawings of this page use.
#[derive(Default)]
pub(crate) struct Used {
    full: BTreeSet<Fill>,
    small: BTreeSet<Fill>,
}

impl Used {
    fn add(&mut self, fills: impl IntoIterator<Item = Fill>) {
        self.full.extend(fills);
    }

    /// The hidden element that defines every pattern once.
    pub(crate) fn page_defs(&self) -> String {
        if self.full.is_empty() && self.small.is_empty() {
            return String::new();
        }
        let list = |set: &BTreeSet<Fill>| set.iter().copied().collect::<Vec<_>>();
        svg::page_defs(&list(&self.full), &list(&self.small))
    }

    /// One hidden element per pattern, marked with its id, so the script can drop those the page has already.
    pub(crate) fn fragment_defs(&self) -> String {
        let one = |fills: &[Fill], small: &[Fill], id: String| {
            let mark = format!("<svg class=\"tile-defs\" data-once=\"{id}\"");
            svg::page_defs(fills, small).replacen("<svg class=\"tile-defs\"", &mark, 1)
        };
        let full = self.full.iter().map(|f| one(&[*f], &[], svg::pattern_id(*f)));
        let small = self.small.iter().map(|f| one(&[], &[*f], format!("{}-thin", svg::pattern_id(*f))));
        full.chain(small).collect()
    }
}

fn note(state: &mut State, fills: impl IntoIterator<Item = Fill>) {
    state.get_or_insert_extension_with(Used::default).add(fills);
}

/// Notes the patterns of a strip. A few tiles of a key have its plain colour and need none.
pub(crate) fn note_strip(state: &mut State, strip: &Strip) {
    let flat = |p: &&Part| p.area.tiles < 4 && matches!(p.fill, Fill::Key(_) | Fill::Other);
    note(state, strip.parts.iter().filter(|p| !flat(p)).map(|p| svg::strip_fill(p.fill)));
}

/// Notes the pattern of a drawing made elsewhere in this crate.
pub(crate) fn use_pattern(state: &mut State, fill: Fill) -> String {
    note(state, [fill]);
    format!("url(#{})", svg::pattern_id(fill))
}

pub(crate) fn safe(html: String) -> Value {
    Value::from_safe_string(html)
}

/// A share of the whole as a percentage for an attribute.
pub(crate) fn part(of: f64) -> String {
    let text = format!("{:.2}", of.clamp(0.0, 1.0) * 100.0);
    format!("{}%", text.trim_end_matches('0').trim_end_matches('.'))
}

/// A key's number, or the name of a pattern that belongs to no key.
pub(crate) fn fill_of(what: &Value) -> Result<Fill, Error> {
    if let Some(slot) = what.as_usize().and_then(|n| u32::try_from(n).ok()) {
        return Ok(Fill::Key(Slot(slot)));
    }
    Ok(match what.as_str() {
        Some("other") => Fill::Other,
        Some("gold") => Fill::Gold,
        Some("held") => Fill::Held,
        Some("stopped") => Fill::Stopped,
        Some("empty") => Fill::Empty,
        Some("loose") => Fill::Loose,
        Some("cost") => Fill::Cost,
        Some("fee") => Fill::Fee,
        Some("refund") => Fill::Refund,
        _ => return Err(wrong(format!("{what} is not a tile: a number, or gold, held, loose, other …"))),
    })
}

/// `tile(key.tile, 28)`: the sign of a key. Hidden from screen readers, because its name always stands beside it.
fn tile(state: &mut State, what: &Value, px: u32) -> Result<Value, Error> {
    let fill = fill_of(what)?;
    if px < 24 {
        state.get_or_insert_extension_with(Used::default).small.insert(fill);
    } else {
        note(state, [fill]);
    }
    Ok(safe(svg::icon(fill, px, Paint::Classes)))
}

/// `len-10` for `Rp 202.268`: large amounts take their type size from the number of characters.
fn size_class(shown: &str) -> String {
    format!("len-{}", shown.chars().count().clamp(4, 14))
}

/// The facts of a floor in the shape of the tile engine. Keys are numbered in the order of the list.
pub(crate) fn account(facts: &FloorFacts) -> Result<Account, Error> {
    let day = |date: &str| -> Result<Day, Error> {
        let mut parts = date.splitn(3, '-').map(|p| p.parse::<i32>().ok());
        let mut next = || parts.next().flatten();
        match (next(), next(), next()) {
            (Some(y), Some(m), Some(d)) => {
                Ok(Day::from_ymd(y, u32::try_from(m).unwrap_or(1), u32::try_from(d).unwrap_or(1)))
            }
            _ => Err(wrong(format!("{date:?} is not a day of a floor"))),
        }
    };
    let (Some(first), Some(last)) = (facts.days.first(), facts.days.last()) else {
        return Err(wrong("a floor needs at least today"));
    };
    let (from, today) = (day(&first.date)?, day(&last.date)?);
    let mut spends = Vec::new();
    for (index, key) in facts.keys.iter().enumerate() {
        for shown in &facts.days {
            for spend in shown.spent.iter().filter(|s| s.key_id == key.id) {
                let key_number = i64::try_from(index).unwrap_or(i64::MAX);
                let amount = spend.amount_idr_micro;
                spends.push(Spend { key: key_number, slot: Slot(key.tile), day: day(&shown.date)?, amount });
            }
        }
    }
    if facts.before_idr_micro.is_positive() {
        let before = from.plus(-1);
        spends.push(Spend { key: blance_tiles::UNNAMED, slot: Slot(0), day: before, amount: facts.before_idr_micro });
    }
    let balance = facts.held_idr_micro.saturating_add(facts.free_idr_micro);
    Ok(Account {
        today,
        from,
        spends,
        balance,
        held: facts.held_idr_micro,
        pace: (!facts.too_early).then_some(facts.pace_idr_micro),
    })
}

/// The narrowest page that shows a wide floor with 15 px type for the days.
const NARROWEST: f64 = 1_180.0;

/// Lays a wide floor whose day names fit when it is `width` px wide; below 1180 px the names have 13 px type.
fn lay_named(account: &Account, place: Place, width: f64) -> Floor {
    let columns = f64::from(Floor::lay(account, &place).along) / width;
    let (letter, air) = if width < NARROWEST { (6.4, 14.0) } else { (7.1, 12.0) };
    Floor::lay(account, &Place { labels: LabelRule::Beside { letter: letter * columns, air: air * columns }, ..place })
}

/// `home_floor(floor, running, width)`: the floor of Home for wide pages and for phones, where the balance stands, the
/// legend and the table. `width` is only needed for a floor that is not as wide as the page.
fn home_floor(
    state: &mut State,
    facts: Serde<FloorFacts>,
    running: Option<bool>,
    width: Option<u32>,
) -> Result<Value, Error> {
    let account = account(&facts)?;
    let place = Place::desktop(&account);
    let width = width.map_or(NARROWEST, f64::from);
    let mut wide = lay_named(&account, place, width);
    let mut stands = hero(account.balance, wide.gold_space(PAGE), Breakpoint::Desktop, PAGE);
    if matches!(stands, HeroLayout::Above(_)) {
        // The number takes the room above, so the floor is lower.
        wide = lay_named(&account, Place { across: place.across.min(8), ..place }, width);
        stands = hero(account.balance, None, Breakpoint::Desktop, PAGE);
    }
    let tall = Floor::lay(&account, &Place::phone());
    note(state, wide.legend.iter().chain(&tall.legend).map(|s| s.fill).chain([Fill::Empty]));

    let running = running.unwrap_or(facts.running_requests > 0);
    let spent = account.total() - account.balance;
    let title = format!(
        "{} of credit since {}: {} spent, {} left. One tile is ",
        text::rupiah(account.total()),
        account.from.short(Lang::En),
        text::rupiah(spent),
        text::rupiah(account.balance),
    );
    let titled = |floor: &Floor| format!("{title}{}.", text::rupiah(floor.unit));
    let along = f64::from(wide.along.max(1));
    let (on_gold, size) = match stands {
        HeroLayout::OnGold(px) => (true, px),
        HeroLayout::Above(px) => (false, px),
    };
    let door = wide.door.map(|d| {
        context! { x => d.x * 40, y => d.y * 40, w => d.w * 40, h => d.h * 40, view => format!("0 0 {} {}", wide.along * 40, wide.across * 40) }
    });
    let name = |entry: &Share| legend_entry(entry, &facts);
    Ok(context! {
        on_gold,
        size,
        gold_from => part(wide.plain_gold().map_or(0.0, |r| f64::from(r.x) / along)),
        gold_after => part(wide.plain_gold().map_or(0.0, |r| 1.0 - f64::from(r.x + r.w) / along)),
        wide => safe(svg::floor(&wide, &titled(&wide), running, Paint::Classes)),
        wide_days => safe(svg::day_strip(&wide.labels, Way::Columns)),
        tall => safe(svg::floor(&tall, &titled(&tall), running, Paint::Classes)),
        tall_days => safe(svg::day_strip(&tall.labels, Way::Rows)),
        unit => wide.unit.get(),
        tall_unit => tall.unit.get(),
        door,
        legend => wide.legend.iter().map(name).collect::<Vec<_>>(),
        table => table(&account, &facts),
        total => account.total().get(),
        spent => spent.get(),
        balance => account.balance.get(),
        forecast => match account.forecast() {
            Forecast::Until(day) if day == account.today => "At this week\u{2019}s pace it runs out today.".to_owned(),
            forecast => keep_dates(&forecast.sentence(Lang::En)),
        },
        forecast_is => forecast_name(account.forecast()),
    })
}

const fn forecast_name(forecast: Forecast) -> &'static str {
    match forecast {
        Forecast::Empty => "empty",
        Forecast::TooEarly => "too_early",
        Forecast::Quiet => "quiet",
        Forecast::Until(_) => "until",
        Forecast::OverAMonth => "over_a_month",
    }
}

/// One entry of the legend with the name of its key.
fn legend_entry(entry: &Share, facts: &FloorFacts) -> Value {
    let key = entry.key.and_then(|k| usize::try_from(k).ok()).and_then(|k| facts.keys.get(k));
    let is = match entry.fill {
        Fill::Key(_) => "key",
        Fill::Other => "other",
        Fill::Held => "held",
        _ => "gold",
    };
    context! {
        is,
        pattern => entry.fill.id(),
        tile => match entry.fill { Fill::Key(slot) => Value::from(slot.0), fill => Value::from(fill.id()) },
        id => key.map(|k| k.id.to_string()),
        name => key.map(|k| k.name.clone()),
        keys => entry.keys,
        amount => entry.amount.get(),
    }
}

/// The numbers of the floor by day, for "Show as table".
fn table(account: &Account, facts: &FloorFacts) -> Value {
    let rows = account.table().into_iter().rev().map(|row| {
        let parts = row.parts.iter().map(|(key, amount)| {
            let key = usize::try_from(*key).ok().and_then(|k| facts.keys.get(k));
            context! {
                name => key.map_or("Before", |k| k.name.as_str()),
                tile => key.map_or(Value::from("other"), |k| Value::from(k.tile)),
                pattern => key.map_or_else(|| "other".to_owned(), |k| Fill::Key(Slot(k.tile)).id()),
                amount => amount.get(),
            }
        });
        context! {
            day => row.day.map(Day::iso),
            name => row.day.map_or_else(|| format!("Before {}", nb(&account.from.date(Lang::En))), |d| nb(&d.short(Lang::En))),
            total => row.total.get(),
            parts => parts.collect::<Vec<_>>(),
        }
    });
    Value::from(rows.collect::<Vec<_>>())
}

/// The thin line of the floor under the header.
fn credit_line(state: &mut State, money: Serde<crate::Money>) -> Value {
    let day = Day(0);
    let spends =
        money.spent.iter().zip(0..).map(|(s, key)| Spend { key, slot: Slot(s.tile), day, amount: s.amount_idr_micro });
    let account = Account {
        today: day,
        from: day,
        spends: spends.collect(),
        balance: money.balance_idr_micro,
        held: money.held_idr_micro,
        pace: None,
    };
    let line = Line::new(&account);
    state.get_or_insert_extension_with(Used::default).small.extend(line.parts.iter().map(|p| p.0));
    let title = format!("{} left of {}", text::rupiah(account.balance), text::rupiah(account.total()));
    safe(svg::line(&line, &title))
}

/// `cap_scale(amounts, 4)`: one scale for all caps of a list. Its methods draw the strips. With `lines=true` a thick line
/// stands at the end of every strip, for pages that explain what a cap is.
#[derive(Debug)]
struct CapScale {
    scale: Scale,
    lines: bool,
}

fn cap_scale(amounts: Vec<i64>, across: Option<u32>, options: Kwargs) -> Result<Value, Error> {
    let lines = options.get::<Option<bool>>("lines")?.unwrap_or(false);
    options.assert_all_used()?;
    let amounts: Vec<Micros> = amounts.into_iter().map(Micros::new).collect();
    let across = across.unwrap_or(4);
    // The number of columns that uses the width best, so that tiles are as large as they can be.
    let used = |scale: &Scale| {
        let tiles = scale.limit.get() as f64 / scale.unit.get().max(1) as f64;
        tiles / f64::from(scale.across * scale.along)
    };
    let best = (20..=26)
        .map(|half| Scale::new(&amounts, across, half * 2))
        .reduce(|a, b| if used(&b) > used(&a) { b } else { a });
    Ok(best.map_or(Value::from(()), |scale| Value::from_object(CapScale { scale, lines })))
}

impl CapScale {
    /// Long numbers would touch each other above the strips, so round millions are written as `200`.
    fn in_millions(&self) -> bool {
        self.scale.ticks.get(1).is_some_and(|t| t.amount.whole_rupiah() % 1_000_000 == 0 && t.amount.is_positive())
    }
}

impl Object for CapScale {
    fn enumerate(self: &Arc<Self>) -> Enumerator {
        Enumerator::Str(&["unit", "ticks", "millions"])
    }

    fn get_value(self: &Arc<Self>, key: &Value) -> Option<Value> {
        match key.as_str()? {
            "unit" => Some(Value::from(self.scale.unit.get())),
            "millions" => Some(Value::from(self.in_millions())),
            "ticks" => {
                let ticks = &self.scale.ticks;
                let last = ticks.len().saturating_sub(1);
                // The last name stands to the left of its mark, so the one before it has less room.
                let end = ticks.last().is_some_and(|t| t.at > 0.85);
                let name = |i: usize, t: &blance_tiles::Tick| match () {
                    () if self.in_millions() => text::count(t.amount.whole_rupiah().unsigned_abs() / 1_000_000),
                    () if i == 0 => nb(&text::rupiah(t.amount)),
                    () => text::count(t.amount.whole_rupiah().unsigned_abs()),
                };
                // Where a scale ends close behind a mark, the two names would run into each other. The mark stays, and
                // its name goes. A strip is 500 px wide on the page these are counted for, a digit 7,4 px.
                let last_length = ticks.last().map_or(0, |t| name(last, t).len());
                let has_room = |at: f64, name: &str| {
                    let needs = ((name.len() + last_length) as f64 * 7.4 + 24.0) / 500.0;
                    ticks.last().is_none_or(|last| !end || last.at - at > needs)
                };
                let ticks = ticks.iter().enumerate().map(|(i, t)| {
                    let last_named = i == last && end;
                    let name = name(i, t);
                    let name = if i == last || i == 0 || has_room(t.at, &name) { name } else { String::new() };
                    let crowded = i % 2 == 1 || (end && i + 1 == last);
                    context! { x => part(t.at), end => last_named, name, wide_only => last > 2 && crowded && !last_named }
                });
                Some(Value::from(ticks.collect::<Vec<_>>()))
            }
            _ => None,
        }
    }

    fn call_method(self: &Arc<Self>, state: &mut State, method: &str, args: &[Value]) -> Result<Value, Error> {
        match method {
            "cap" => {
                let (slot, cap, spent, held): (u32, i64, i64, i64) = from_args(args)?;
                let cap = Cap { cap: Micros::new(cap), spent: Micros::new(spent), held: Micros::new(held) };
                let strip = self.scale.cap(&cap, Fill::Key(Slot(slot)));
                let title = format!("{} of {} spent", text::rupiah(cap.spent), text::rupiah(cap.cap));
                let mut svg = svg::strip(&strip, &title, Paint::Classes);
                let is_full = cap.spent.saturating_add(cap.held) >= cap.cap;
                if is_full || (self.lines && strip.broken.is_none()) {
                    // Nothing is left: the cap itself closes the strip.
                    let class = if is_full { "cap-end" } else { "cap-line" };
                    let x = f64::from(strip.along) * 40.0 * strip.end() + 8.0;
                    let mark = format!("<path class=\"{class}\" d=\"M{x:.0} -16V{}\"/></svg>", strip.across * 40 + 16);
                    svg = svg.replacen("</svg>", &mark, 1);
                }
                note_strip(state, &strip);
                Ok(context! { svg => safe(svg), broken => strip.broken.is_some() })
            }
            "credit" => {
                let (balance, held): (i64, i64) = from_args(args)?;
                let strip = self.scale.credit(Micros::new(balance), Micros::new(held));
                note_strip(state, &strip);
                let title = format!("{} left", text::rupiah(Micros::new(balance)));
                let svg = svg::strip(&strip, &title, Paint::Classes);
                Ok(context! { svg => safe(svg), broken => strip.broken.is_some() })
            }
            _ => Err(Error::new(ErrorKind::UnknownMethod, format!("a scale has cap() and credit(), not {method}()"))),
        }
    }
}

/// The money of a key as the account API sends it.
#[derive(Debug, Deserialize)]
struct KeyFacts {
    tile: u32,
    cap_idr_micro: Micros,
    spent_idr_micro: Micros,
    held_idr_micro: Micros,
}

/// `runner(k)`: the tall runner of one key. The amount left stands on its gold end when that has at least four whole rows.
/// With `cover` the drawing fills a place of any shape, and what does not fit is cut at the top and at the right.
fn runner(
    state: &mut State,
    key: Serde<KeyFacts>,
    across: Option<u32>,
    most: Option<u32>,
    cover: Option<bool>,
) -> Value {
    let slot = key.tile;
    let cap = Cap { cap: key.cap_idr_micro, spent: key.spent_idr_micro, held: key.held_idr_micro };
    let strip = blance_tiles::runner(&cap, Fill::Key(Slot(slot)), across.unwrap_or(12), most.unwrap_or(264));
    note_strip(state, &strip);
    let lane = strip.across * 2;
    let gold = strip.parts.iter().find(|p| p.fill == Fill::Gold).map(|p| &p.area);
    let (first, last) = gold.map_or((0, 0), |g| (g.start.div_ceil(lane) * 2, (g.start + g.tiles) / lane * 2));
    let along = f64::from(strip.along.max(1));
    let title = format!("{} of its cap of {} spent", text::rupiah(cap.spent), text::rupiah(cap.cap));
    let mut drawing = svg::strip(&strip, &title, Paint::Classes);
    if cover == Some(true) {
        drawing = drawing.replacen("<svg", "<svg preserveAspectRatio=\"xMinYMax slice\"", 1);
    }
    context! {
        svg => safe(drawing),
        unit => strip.unit.get(),
        on_gold => last >= first + 4,
        above => part(f64::from(first) / along),
        below => part(1.0 - f64::from(last) / along),
        spent_part => part(f64::from(strip.tiles_of(Fill::Key(Slot(slot)))) / f64::from(lane) * 2.0 / along),
    }
}

/// `request_strip(tile, held, used, settled=false, largest=…)`: one request, framed gold while it runs, plain gold for
/// what came back. `largest` is the largest hold of the list.
fn request_strip(state: &mut State, slot: u32, held: i64, used: i64, options: Kwargs) -> Result<Value, Error> {
    let settled = options.get::<Option<bool>>("settled")?.unwrap_or(false);
    let (held, used) = (Micros::new(held), Micros::new(used));
    let largest = options.get::<Option<i64>>("largest")?.map_or(held, Micros::new);
    options.assert_all_used()?;
    let strip = blance_tiles::request(held, used, settled, Fill::Key(Slot(slot)), largest);
    note_strip(state, &strip);
    let title = if settled {
        format!("{} cost, {} returned", text::rupiah(used), text::rupiah(held.minus_or_zero(used)))
    } else {
        format!("{} of {} held is used", text::rupiah(used), text::rupiah(held))
    };
    let key = f64::from(strip.tiles_of(Fill::Key(Slot(slot)))) / 2.0 / f64::from(strip.along.max(1));
    Ok(context! {
        svg => safe(svg::strip(&strip, &title, Paint::Classes)),
        unit => strip.unit.get(),
        used_part => part(key),
        end => part(strip.end()),
    })
}

/// Spending per day as columns of the key's own tiles, one small drawing per day, all to one scale.
fn day_columns(state: &mut State, slot: u32, amounts: Vec<i64>, rows: Option<u32>) -> Value {
    let amounts: Vec<Micros> = amounts.into_iter().map(Micros::new).collect();
    let fill = Fill::Key(Slot(slot));
    note(state, [fill]);
    let strip = blance_tiles::daily(&amounts, fill, rows.unwrap_or(8));
    let columns = strip.parts.iter().map(|p| {
        let top = p.area.rects.iter().map(|r| r.y).min().unwrap_or(strip.across);
        let left = p.area.rects.iter().map(|r| r.x).min().unwrap_or(0) / 2 * 2;
        // Figures close at the foot of a column, so an odd height leaves the open figure at the top.
        let height = strip.across - top;
        let down = height % 2;
        let rects = p.area.rects.iter().map(|r| Rect { x: r.x - left, y: r.y - top + down, ..*r }).collect();
        let drawing = one_fill(fill, rects, (2, height), "day-column");
        let moved = format!("viewBox=\"0 {} ", down * 40);
        safe(drawing.as_str().unwrap_or_default().replacen("viewBox=\"0 0 ", &moved, 1))
    });
    context! { unit => strip.unit.get(), columns => columns.collect::<Vec<_>>() }
}

/// A drawing of one pattern. `size` is in tiles.
fn one_fill(fill: Fill, rects: Vec<Rect>, size: (u32, u32), class: &str) -> Value {
    if rects.is_empty() {
        return safe(String::new());
    }
    let tiles = rects.iter().map(|r| r.tiles()).sum();
    let part = Part { fill, area: Area { start: 0, tiles, rects } };
    let strip =
        Strip { unit: Micros::ZERO, way: Way::Columns, across: size.1, along: size.0, parts: vec![part], broken: None };
    let drawing = svg::strip(&strip, "", Paint::Classes);
    safe(drawing.replacen("class=\"tile-strip\"", &format!("class=\"{class}\""), 1).replacen(
        "role=\"img\" aria-label=\"\"",
        "aria-hidden=\"true\"",
        1,
    ))
}

/// Credit that a payment would add, behind the credit there is. `rows` high on wide pages, 14 columns on phones.
fn adding(state: &mut State, facts: Serde<FloorFacts>, amount: i64, rows: Option<u32>) -> Result<Value, Error> {
    let account = account(&facts)?;
    let amount = Micros::new(amount);
    let lay = |place: &Place| Adding::lay(&account, amount, place).map_err(|error| wrong(error.to_string()));
    let wide = lay(&Place::money(rows.unwrap_or(8)))?;
    let tall = lay(&Place::phone())?;
    note(state, [Fill::Gold, Fill::Loose, Fill::Empty]);
    let title = format!("{} left now and {} more", text::rupiah(account.balance), text::rupiah(amount));
    // The present balance stands on its gold when there is room for 64 px digits beside a margin of 48 px, and for the
    // line below them on the narrowest page that shows this floor.
    let tile = PAGE / f64::from(wide.along.max(1));
    let room = wide.plain_gold().map_or(0.0, |gold| f64::from(gold.w) * tile);
    let on_gold = room >= (64.0 * blance_tiles::number_width(account.balance) + 72.0).max(405.0);
    Ok(context! {
        wide => safe(svg::adding(&wide, &title, Paint::Classes)),
        wide_days => safe(svg::day_strip(&wide.labels, Way::Columns)),
        tall => safe(svg::adding(&tall, &title, Paint::Classes)),
        tall_days => safe(svg::day_strip(&tall.labels, Way::Rows)),
        unit => wide.unit.get(),
        tall_unit => tall.unit.get(),
        on_gold,
        until => wide.until().map(Day::iso),
        lasts => forecast_name(wide.forecast),
    })
}

/// `gold(amount, unit, rows, loose=true, px=20)`: a block of gold with exactly amount ÷ unit tiles; loose while it is not
/// paid. `px` is the size of one tile; without it the drawing is as wide as its place.
fn gold(state: &mut State, amount: i64, unit: i64, rows: u32, options: Kwargs) -> Result<Value, Error> {
    let loose = options.get::<Option<bool>>("loose")?.unwrap_or(false);
    let px = options.get::<Option<u32>>("px")?;
    options.assert_all_used()?;
    let fill = if loose { Fill::Loose } else { Fill::Gold };
    note(state, [fill]);
    let tiles = u32::try_from((amount + unit / 2) / unit.max(1)).unwrap_or(1).clamp(1, 600);
    let rows = rows.clamp(1, 40);
    let rects = lay(0, tiles, rows, Way::Columns);
    let along = rects.iter().map(|r| r.x + r.w).max().unwrap_or(1);
    let across = rects.iter().map(|r| r.y + r.h).max().unwrap_or(1);
    let drawing = one_fill(fill, rects, (along, across), "gold-block");
    Ok(match (px, drawing.as_str()) {
        (Some(px), Some(svg)) => {
            let sized = format!("<svg width=\"{}\" height=\"{}\"", along * px, across * px);
            safe(svg.replacen("<svg", &sized, 1))
        }
        _ => drawing,
    })
}

/// `arrived([57000, 60000], 1000, 4)`: what is there of an amount, as gold on a floor of the whole amount, in whole rupiah.
/// With `true` at the end the tiles are loose: the money came, but it is not credit yet.
fn arrived(state: &mut State, amounts: Vec<i64>, unit: i64, rows: u32, loose: Option<bool>) -> Result<Value, Error> {
    let [came, whole] = amounts[..] else { return Err(wrong("arrived() takes [what came, the whole]")) };
    let fill = if loose == Some(true) { Fill::Loose } else { Fill::Gold };
    let tiles = |amount: i64| u32::try_from((amount + unit / 2) / unit.max(1)).unwrap_or(0).min(600);
    let (gold, all) = (tiles(came), tiles(whole.max(came)).max(1));
    let rows = rows.clamp(1, 40);
    let laid = [(fill, 0, gold), (Fill::Empty, gold, all.saturating_sub(gold))].into_iter().filter(|(_, _, n)| *n > 0);
    let parts = laid.map(|(fill, start, tiles)| Part {
        fill,
        area: Area { start, tiles, rects: lay(start, tiles, rows, Way::Columns) },
    });
    let parts: Vec<Part> = parts.collect();
    let along = all.div_ceil(rows * 2) * 2;
    let strip = Strip { unit: Micros::ZERO, way: Way::Columns, across: rows, along, parts, broken: None };
    note_strip(state, &strip);
    let title = format!("{} of {} arrived", text::rupiah(Micros::rupiah(came)), text::rupiah(Micros::rupiah(whole)));
    Ok(safe(svg::strip(&strip, &title, Paint::Classes)))
}

/// Floor on which nothing is laid yet.
fn bare_floor(state: &mut State, columns: u32, rows: u32) -> Value {
    note(state, [Fill::Empty]);
    let rects = vec![Rect { x: 0, y: 0, w: columns, h: rows }];
    one_fill(Fill::Empty, rects, (columns, rows), "bare-floor")
}

/// The operator's month: what customers spent, divided into where it went. Fine tiles for wide pages, larger ones for
/// phones.
fn month_floor(state: &mut State, spent: i64, cost: i64, fees: i64, refunds: i64) -> Value {
    let month = Month {
        spent: Micros::new(spent),
        provider_cost: Micros::new(cost),
        fees: Micros::new(fees),
        refunds: Micros::new(refunds),
    };
    let fine = month.lay(8, 480);
    // A month with fewer tiles gets fewer rows, so that the drawing keeps its height.
    let wide = if fine.tiles() < 300 { month.lay(6, 480) } else { fine };
    let tall = month.lay(8, 240);
    note_strip(state, &wide);
    let lane = wide.across * 2;
    let gold = wide.parts.iter().find(|p| p.fill == Fill::Gold).map(|p| &p.area);
    let columns = f64::from(wide.along.max(1));
    let (first, last) = gold.map_or((0, 0), |g| (g.start.div_ceil(lane) * 2, (g.start + g.tiles) / lane * 2));
    let title = format!("{} spent by customers, {} kept", text::rupiah(month.spent), text::rupiah(month.kept()));
    context! {
        wide => safe(svg::strip(&wide, &title, Paint::Classes)),
        tall => safe(svg::strip(&tall, &title, Paint::Classes)),
        unit => wide.unit.get(),
        tall_unit => tall.unit.get(),
        kept => month.kept().get(),
        on_gold => last >= first + 14,
        gold_from => part(f64::from(first) / columns),
    }
}

/// `share_strip([["cost", 3910], ["gold", 1970]], 5880, 40)`: amounts side by side in one course, two rows high. The
/// largest amount of the list fills all `along` columns.
fn share_strip(state: &mut State, parts: Vec<Value>, largest: i64, along: u32) -> Result<Value, Error> {
    let mut amounts: Vec<(Fill, Micros)> = Vec::new();
    for entry in &parts {
        amounts.push((fill_of(&entry.get_item_by_index(0)?)?, Micros::new(entry.get_item_by_index(1)?.try_into()?)));
    }
    let along = along.clamp(2, 200);
    let unit = Micros::new((largest / i64::from(along * 2)).max(1));
    let mut at = 0;
    let mut laid: BTreeMap<u32, Part> = BTreeMap::new();
    for (fill, amount) in amounts {
        let tiles = blance_tiles::tile_count(amount, unit).min((along * 2).saturating_sub(at));
        if tiles > 0 {
            laid.insert(at, Part { fill, area: Area { start: at, tiles, rects: lay(at, tiles, 2, Way::Columns) } });
            at += tiles;
        }
    }
    let strip = Strip { unit, way: Way::Columns, across: 2, along, parts: laid.into_values().collect(), broken: None };
    note_strip(state, &strip);
    let drawing = svg::strip(&strip, "", Paint::Classes);
    Ok(safe(drawing.replacen("role=\"img\" aria-label=\"\"", "aria-hidden=\"true\"", 1)))
}

/// `split_bar([[0, 57000], [2, 22000]], largest)`: one flat bar, divided by the colours of the keys that spent it. The
/// largest amount of the list is as wide as its place.
fn split_bar(parts: Vec<Value>, largest: i64) -> Result<Value, Error> {
    let mut amounts = Vec::with_capacity(parts.len());
    for entry in &parts {
        let amount: i64 = entry.get_item_by_index(1)?.try_into()?;
        amounts.push((fill_of(&entry.get_item_by_index(0)?)?, amount.max(0) as f64));
    }
    let whole: f64 = amounts.iter().map(|a| a.1).sum();
    let mut out = format!(
        "<svg class=\"split-bar\" width=\"{}\" height=\"12\" aria-hidden=\"true\">",
        part((whole / largest.max(1) as f64).max(0.01))
    );
    let mut at = 0.0;
    for (fill, amount) in amounts.into_iter().filter(|a| a.1 > 0.0) {
        let family = fill.colour().unwrap_or(blance_tiles::Colour::Grey).name();
        let (start, wide) = (part(at / whole), part(amount / whole));
        let line = if at > 0.0 { "<path class=\"split-joint\" d=\"M0 0h2v12h-2z\"/>" } else { "" };
        out.push_str(&format!(
            "<svg x=\"{start}\" width=\"{wide}\"><rect class=\"t-body tile-{family}\" width=\"100%\" height=\"12\"/>{line}</svg>"
        ));
        at += amount;
    }
    out.push_str("</svg>");
    Ok(safe(out))
}

/// `gold_bar(count, unit, most)`: a number of things that money buys, as gold in two courses. One tile is `unit` things and
/// half a tile the half of it. `most` is the largest number of the list, so all its bars share one scale. Take a unit that
/// gives the largest about 50 tiles.
fn gold_bar(state: &mut State, count: i64, unit: i64, most: i64) -> Value {
    note(state, [Fill::Gold]);
    let along = u32::try_from(most.max(count) / unit.max(1) / 2 + 1).unwrap_or(200).next_multiple_of(2).clamp(2, 200);
    let halves = (count.saturating_mul(4) / unit.max(1) + 1) / 2;
    let halves = u32::try_from(halves).unwrap_or(1).clamp(1, along * 4);
    let (whole, half) = (halves / 2, halves % 2);
    let path = |rects: &[Rect]| -> String {
        rects.iter().map(|r| format!("M{} {}h{2}v{3}h-{2}z", r.x * 40, r.y * 40, r.w * 40, r.h * 40)).collect()
    };
    let mut d = path(&lay(0, whole, 2, Way::Columns));
    if half > 0 {
        let end = lay(whole, 1, 2, Way::Columns);
        d.push_str(&end.iter().map(|r| format!("M{} {}h20v40h-20z", r.x * 40, r.y * 40)).collect::<String>());
    }
    // The line goes around the whole run, so the joints inside stay fine.
    let lanes = whole / 4 * 2;
    let rest = whole % 4 * 2 + half;
    let (top, foot) = (rest.min(4) * 20, rest.saturating_sub(4) * 20);
    let x = lanes * 40;
    let edge =
        if x + foot > 0 { format!("M0 0H{}V40H{}V80H0z", x + top, x + foot) } else { format!("M0 0H{top}V40H0z") };
    safe(format!(
        "<svg class=\"gold-bar\" viewBox=\"0 0 {} 80\" aria-hidden=\"true\"><path fill=\"url(#tile-gold)\" d=\"{d}\"/>\
         <path class=\"t-edge is-gold\" d=\"{edge}\"/></svg>",
        along * 40
    ))
}
