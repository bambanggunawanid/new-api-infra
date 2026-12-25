use std::collections::BTreeMap;

use blance_money::Micros;
use serde::{Deserialize, Serialize};

use crate::day::{Day, Lang};
use crate::hero::Space;
use crate::lay::{Area, Rect, Way};
use crate::share::{MOST_TILES, Steps, share, tile_count, unit};
use crate::slot::{Fill, Slot};

/// The database id of a key.
pub type KeyId = i64;

/// Spending that is only known as a sum, for example everything before the first day. It is part of "Other keys".
pub const UNNAMED: KeyId = -1;

/// The largest keys keep their own pattern on the floor; the rest are "Other keys".
pub const OWN_PATTERNS: usize = 4;
/// Longest period on the floor, today included.
pub const MAX_DAYS: i32 = 31;
/// The furthest day a forecast names, counted from today.
pub const AHEAD: i32 = 30;

/// What one key spent on one day.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Spend {
    pub key: KeyId,
    pub slot: Slot,
    pub day: Day,
    pub amount: Micros,
}

/// Everything the floor shows. The account API sends the same structure, so every client draws the same floor.
///
/// Money adds up: opening balance and credit added since `from` = `spends` + `balance`, and `held` is part of
/// `balance`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub today: Day,
    /// First day shown, from [`first_day`]. Older spending becomes "Before …".
    pub from: Day,
    /// In any order. Days after today count as today.
    pub spends: Vec<Spend>,
    /// All credit that is not spent, held money included.
    pub balance: Micros,
    /// Set aside for running requests.
    pub held: Micros,
    /// Spending per day, or `None` with less than two days of history.
    pub pace: Option<Micros>,
}

/// The first day of the floor: the later of six days ago and the first credit, stretched back to the last top-up if
/// that is older, but never more than [`MAX_DAYS`] days in all.
pub fn first_day(today: Day, first_credit: Option<Day>, last_top_up: Option<Day>) -> Day {
    let week = today.plus(-6);
    let start = first_credit.map_or(week, |day| day.max(week));
    let start = last_top_up.map_or(start, |day| day.min(start));
    start.clamp(today.plus(1 - MAX_DAYS), today)
}

/// How long the credit lasts at the present pace.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "is", content = "day")]
pub enum Forecast {
    /// Nothing is left.
    Empty,
    /// Less than two days of history.
    TooEarly,
    /// Nothing was spent in the period, so there is no pace.
    Quiet,
    /// The last day that is fully covered.
    Until(Day),
    /// Longer than [`AHEAD`] days. One week of use does not carry a date further than that.
    OverAMonth,
}

impl Forecast {
    pub fn new(balance: Micros, pace: Option<Micros>, today: Day) -> Self {
        if !balance.is_positive() {
            return Self::Empty;
        }
        match pace {
            None => Self::TooEarly,
            Some(pace) if !pace.is_positive() => Self::Quiet,
            Some(pace) => match i32::try_from(balance.get() / pace.get()) {
                Ok(days) if days <= AHEAD => Self::Until(today.plus(days)),
                _ => Self::OverAMonth,
            },
        }
    }

    /// The last day that a drawing gives a name.
    pub(crate) fn last_named(self, today: Day) -> Option<Day> {
        match self {
            Self::Until(day) => Some(day),
            Self::OverAMonth => Some(today.plus(AHEAD)),
            _ => None,
        }
    }

    /// The sentence after the balance.
    pub fn sentence(self, lang: Lang) -> String {
        match (self, lang) {
            (Self::Empty, Lang::En) => "Requests are refused until you add credit.".to_owned(),
            (Self::Empty, Lang::Id) => "Permintaan ditolak sampai Anda menambah saldo.".to_owned(),
            (Self::TooEarly, Lang::En) => "Too early to say how long it lasts.".to_owned(),
            (Self::TooEarly, Lang::Id) => "Belum bisa diperkirakan cukup sampai kapan.".to_owned(),
            (Self::Quiet, Lang::En) => "Nothing was spent this week.".to_owned(),
            (Self::Quiet, Lang::Id) => "Tidak ada pemakaian minggu ini.".to_owned(),
            (Self::Until(day), Lang::En) => format!("At this week\u{2019}s pace it lasts to {}.", day.long(lang)),
            (Self::Until(day), Lang::Id) => {
                format!("Dengan pemakaian minggu ini, cukup sampai {}.", day.long(lang))
            }
            (Self::OverAMonth, Lang::En) => "At this week\u{2019}s pace it lasts more than 30 days.".to_owned(),
            (Self::OverAMonth, Lang::Id) => "Dengan pemakaian minggu ini, cukup lebih dari 30 hari.".to_owned(),
        }
    }
}

/// One row of "Show as table".
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DayRow {
    /// `None` is everything before the first day.
    pub day: Option<Day>,
    pub total: Micros,
    /// Largest key first.
    pub parts: Vec<(KeyId, Micros)>,
}

impl Account {
    /// The same numbers as the floor, exact, by day and key. Days without spending are left out.
    pub fn table(&self) -> Vec<DayRow> {
        let mut days: BTreeMap<Option<Day>, BTreeMap<KeyId, Micros>> = BTreeMap::new();
        for spend in self.spends.iter().filter(|s| s.amount.is_positive()) {
            let sum = days.entry(self.shown_day(spend.day)).or_default().entry(spend.key).or_default();
            *sum = sum.saturating_add(spend.amount);
        }
        let row = |(day, parts): (Option<Day>, BTreeMap<KeyId, Micros>)| {
            let mut parts: Vec<_> = parts.into_iter().collect();
            parts.sort_by_key(|&(key, amount)| (std::cmp::Reverse(amount), key));
            DayRow { day, total: sum(parts.iter().map(|p| p.1)), parts }
        };
        days.into_iter().map(row).collect()
    }

    pub fn forecast(&self) -> Forecast {
        Forecast::new(self.balance, self.pace, self.today)
    }

    /// Money the floor stands for: all spending shown and all that is left.
    pub fn total(&self) -> Micros {
        sum(self.spends.iter().map(|s| s.amount).chain([self.balance]))
    }

    fn shown_day(&self, day: Day) -> Option<Day> {
        (day >= self.from).then_some(day.min(self.today))
    }
}

fn sum(amounts: impl Iterator<Item = Micros>) -> Micros {
    amounts.filter(|a| a.is_positive()).fold(Micros::ZERO, Micros::saturating_add)
}

/// How much room a day name needs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LabelRule {
    /// Names stand beside each other above the floor: columns per letter, and columns of air around a name.
    Beside { letter: f64, air: f64 },
    /// Names stand below each other at the left of the floor: rows per name.
    Below { rows: f64 },
}

/// Where a floor is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub way: Way,
    /// Rows of a wide floor, columns on a phone. Even numbers close all figures.
    pub across: u32,
    pub max_tiles: u32,
    /// The floor is at least this long, so a small account still has a floor.
    pub min_along: u32,
    /// Smallest useful "Add credit" door: along the money, and across it.
    pub door: (u32, u32),
    pub labels: LabelRule,
    pub lang: Lang,
}

impl Place {
    /// Desktop Home: up to 460 tiles, edge to edge. Rows follow from the money, so the floor keeps its height.
    pub fn desktop(account: &Account) -> Self {
        const MOST: u32 = 460;
        let total = account.total();
        let tiles = tile_count(total, unit(total, MOST, Steps::Coarse));
        Self {
            way: Way::Columns,
            across: rows_for(tiles),
            max_tiles: MOST,
            min_along: 30,
            door: (2, 4),
            labels: LabelRule::Beside { letter: 0.23, air: 0.35 },
            lang: Lang::En,
        }
    }

    /// Phones: 14 columns and at most 14 rows.
    pub const fn phone() -> Self {
        Self {
            way: Way::Rows,
            across: 14,
            max_tiles: 196,
            min_along: 8,
            door: (2, 6),
            // 24 px on a phone 390 px wide, 20 px at 320.
            labels: LabelRule::Below { rows: 1.1 },
            lang: Lang::En,
        }
    }

    /// The Money page on a desktop: a little fewer tiles than Home, so the loose ones stay countable.
    pub const fn money(rows: u32) -> Self {
        Self {
            way: Way::Columns,
            across: rows,
            max_tiles: 400,
            min_along: 34,
            door: (2, 4),
            labels: LabelRule::Beside { letter: 0.23, air: 0.35 },
            lang: Lang::En,
        }
    }

    /// A terminal: one tile is one character, `columns` wide and `rows` lines high.
    pub fn terminal(columns: u32, rows: u32) -> Self {
        let (columns, rows) = (columns.clamp(8, 400) / 2 * 2, rows.clamp(1, 40));
        Self {
            way: Way::Columns,
            across: rows,
            max_tiles: (columns * rows).min(MOST_TILES),
            min_along: columns.min(MOST_TILES / rows),
            door: (columns, rows),
            labels: LabelRule::Beside { letter: 1.0, air: 1.0 },
            lang: Lang::En,
        }
    }

    #[must_use]
    pub const fn in_language(mut self, lang: Lang) -> Self {
        self.lang = lang;
        self
    }
}

/// Rows of a wide floor, so that it is about four times as wide as high.
fn rows_for(tiles: u32) -> u32 {
    let miss = |rows: u32| {
        let along = f64::from(tiles.max(120).div_ceil(rows * 2) * 2);
        (f64::from(rows) * 4.0 / along).ln().abs()
    };
    [6, 8, 10, 12].into_iter().min_by(|a, b| miss(*a).total_cmp(&miss(*b))).unwrap_or(10)
}

/// The tiles one key laid on one day.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Run {
    pub fill: Fill,
    /// `None` for "Other keys".
    pub key: Option<KeyId>,
    /// `None` is before the first day.
    pub day: Option<Day>,
    pub amount: Micros,
    pub area: Area,
}

/// One entry of the legend: a key, "Other keys", held money or free gold.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Share {
    pub fill: Fill,
    pub key: Option<KeyId>,
    /// How many keys are in here: 1, or more for "Other keys"; 0 for held money and gold.
    pub keys: u32,
    pub amount: Micros,
    pub tiles: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum When {
    Before,
    Past,
    Today,
    Future,
}

/// A stretch of the day strip. Positions are parts of the whole length of the floor, 0 to 1.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Label {
    pub when: When,
    /// First and last day in this stretch.
    pub from: Day,
    pub to: Day,
    pub start: f64,
    pub end: f64,
    /// The name of the stretch: `Sat 19, Sun 20`. Today always has one; others are empty when there is no room for a name.
    pub text: String,
    /// The same for narrow places: `19, 20`.
    pub short: String,
}

/// Money as tiles, ready to draw.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Floor {
    /// One tile is this much.
    pub unit: Micros,
    pub way: Way,
    /// Rows of a wide floor, columns on a phone.
    pub across: u32,
    /// Length in tiles, bare end included. Always even.
    pub along: u32,
    /// Tiles laid: spent, held and free.
    pub tiles: u32,
    /// In time order.
    pub runs: Vec<Run>,
    pub held: Area,
    pub free: Area,
    /// Floor without tiles after the gold.
    pub bare: Area,
    /// The bare end when it is large enough for the "Add credit" door.
    pub door: Option<Rect>,
    pub labels: Vec<Label>,
    /// Keys by size, then "Other keys", held money, gold. Entries without money are left out.
    pub legend: Vec<Share>,
    pub forecast: Forecast,
}

impl Floor {
    /// Lays the floor. Never fails: wrong or negative amounts count as nothing.
    pub fn lay(account: &Account, place: &Place) -> Self {
        let across = place.across.clamp(1, MOST_TILES / 2);
        let balance = account.balance.minus_or_zero(Micros::ZERO);
        let held = account.held.minus_or_zero(Micros::ZERO).min(balance);
        let free = balance - held;

        let keys = rank(&account.spends);
        // One key more keeps its pattern too: "1 other key" would hide a name and save no room.
        let most = if keys.len() == OWN_PATTERNS + 1 { keys.len() } else { OWN_PATTERNS };
        let own_patterns = keys.iter().take(most).filter(|k| k.key != UNNAMED).count();
        let own = |key: KeyId| keys.iter().take(own_patterns).position(|k| k.key == key);
        let mut legend: Vec<Share> = Vec::with_capacity(OWN_PATTERNS + 3);
        for (i, k) in keys.iter().enumerate() {
            let named = u32::from(k.key != UNNAMED);
            if i < own_patterns {
                let fill = Fill::Key(k.slot);
                legend.push(Share { fill, key: Some(k.key), keys: 1, amount: k.amount, tiles: 0 });
            } else if i == own_patterns {
                legend.push(Share { fill: Fill::Other, key: None, keys: named, amount: k.amount, tiles: 0 });
            } else if let Some(other) = legend.last_mut() {
                other.keys += named;
                other.amount = other.amount.saturating_add(k.amount);
            }
        }
        let patterns = legend.len();
        legend.push(Share { fill: Fill::Held, key: None, keys: 0, amount: held, tiles: 0 });
        legend.push(Share { fill: Fill::Gold, key: None, keys: 0, amount: free, tiles: 0 });

        let amounts: Vec<Micros> = legend.iter().map(|s| s.amount).collect();
        let total = sum(amounts.iter().copied());
        let unit = unit(total, place.max_tiles, Steps::Coarse);
        let tiles = tile_count(total, unit);
        for (entry, n) in legend.iter_mut().zip(share(&amounts, tiles)) {
            entry.tiles = n;
        }

        // Per pattern and day, first exact, then in tiles.
        let mut days: Vec<BTreeMap<Option<Day>, Micros>> = vec![BTreeMap::new(); patterns];
        for spend in account.spends.iter().filter(|s| s.amount.is_positive()) {
            let sum = days[own(spend.key).unwrap_or(patterns - 1)].entry(account.shown_day(spend.day)).or_default();
            *sum = sum.saturating_add(spend.amount);
        }
        let mut order: Vec<(Option<Day>, usize, Micros, u32)> = Vec::new();
        for (pattern, days) in days.iter().enumerate() {
            let amounts: Vec<Micros> = days.values().copied().collect();
            let counts = share(&amounts, legend[pattern].tiles);
            order.extend(days.iter().zip(counts).map(|((day, amount), n)| (*day, pattern, *amount, n)));
        }
        order.sort_by_key(|&(day, pattern, ..)| (day, pattern));

        let mut at = 0;
        let mut runs = Vec::with_capacity(order.len());
        for (day, pattern, amount, n) in order {
            if n > 0 {
                let Share { fill, key, .. } = legend[pattern];
                runs.push(Run { fill, key, day, amount, area: Area::new(at, n, across, place.way) });
                at += n;
            }
        }
        let held = Area::new(at, legend[patterns].tiles, across, place.way);
        let free = Area::new(at + held.tiles, legend[patterns + 1].tiles, across, place.way);
        legend.retain(|entry| entry.amount.is_positive());

        let along = (tiles.div_ceil(across * 2) * 2).max(place.min_along.min(MOST_TILES / across).next_multiple_of(2));
        let bare = Area::new(tiles, along * across - tiles, across, place.way);
        let door = door(tiles, along, across, place);
        let mut floor = Self {
            unit,
            way: place.way,
            across,
            along,
            tiles,
            runs,
            held,
            free,
            bare,
            door,
            labels: Vec::new(),
            legend,
            forecast: account.forecast(),
        };
        floor.labels = floor.name_days(account, place);
        floor
    }

    /// Width and height in tiles.
    pub const fn size(&self) -> (u32, u32) {
        match self.way {
            Way::Columns => (self.along, self.across),
            Way::Rows => (self.across, self.along),
        }
    }

    /// Tiles laid by keys.
    pub fn spent_tiles(&self) -> u32 {
        self.held.start
    }

    /// The largest rectangle of free gold that crosses the whole floor. The balance may stand here.
    pub fn plain_gold(&self) -> Option<Rect> {
        let lane = self.across * 2;
        let (first, last) = (self.free.start.div_ceil(lane), (self.free.start + self.free.tiles) / lane);
        let lanes = last.checked_sub(first).filter(|n| *n > 0)?;
        Some(match self.way {
            Way::Columns => Rect { x: first * 2, y: 0, w: lanes * 2, h: self.across },
            Way::Rows => Rect { x: 0, y: first * 2, w: self.across, h: lanes * 2 },
        })
    }

    /// The size of [`Floor::plain_gold`] in pixels when the floor is `width` pixels wide.
    pub fn gold_space(&self, width: f64) -> Option<Space> {
        let tile = width / f64::from(self.size().0.max(1));
        self.plain_gold().map(|r| Space { width: f64::from(r.w) * tile, height: f64::from(r.h) * tile })
    }

    fn name_days(&self, account: &Account, place: &Place) -> Vec<Label> {
        let strip = DayStrip::new(self.across, self.along, place);
        let part = |tile: u32| strip.part(f64::from(tile));
        let need = |text: &str| strip.need(text);

        // Days with tiles, as stretches of the floor. Held money belongs to today.
        let mut spans: Vec<(Option<Day>, u32, u32)> = Vec::new();
        for run in self.runs.iter().filter(|r| r.day != Some(account.today)) {
            match spans.last_mut() {
                Some(last) if last.0 == run.day => last.2 = run.area.start + run.area.tiles,
                _ => spans.push((run.day, run.area.start, run.area.start + run.area.tiles)),
            }
        }
        let today_starts = spans.last().map_or(0, |s| s.2);
        let mut labels: Vec<Label> = Vec::new();
        for (day, start, end) in spans {
            let next = name(day, day, account.from, part(start), part(end), place.lang);
            // A stretch that is too narrow for its name takes the next day in.
            match labels.last_mut() {
                Some(last) if last.end - last.start < need(&last.text) => join(last, &next, account.from, place.lang),
                _ => labels.push(next),
            }
        }
        if let [.., previous, last] = &mut labels[..]
            && last.end - last.start < need(&last.text)
        {
            let next = last.clone();
            join(previous, &next, account.from, place.lang);
            labels.pop();
        }
        // Today always has its name, even when nothing was spent yet; it takes the room from its neighbours.
        let gold = self.free.start;
        let text = today_name(place.lang);
        let width = need(text).min(1.0);
        let start = part(today_starts).min(1.0 - width);
        let end = part(gold).max(start + width).min(1.0);
        for label in &mut labels {
            label.end = label.end.min(start);
            label.start = label.start.min(label.end);
        }
        for label in &mut labels {
            if label.end - label.start < need(&label.text) {
                // Too many days for this space: the plain dates, else the first day, else no name.
                let names = [span(label.from, label.to, place.lang), label.from.short(place.lang), String::new()];
                let fits = |text: &String| text.is_empty() || need(text) <= label.end - label.start;
                label.text = names.into_iter().find(fits).filter(|_| label.when == When::Past).unwrap_or_default();
                if label.text.is_empty() || matches!(place.labels, LabelRule::Below { .. }) {
                    label.text.clear();
                    label.short.clear();
                }
            }
        }
        labels.push(Label {
            when: When::Today,
            from: account.today,
            to: account.today,
            start,
            end,
            text: text.to_owned(),
            short: text.to_owned(),
        });

        if let Some(until) = self.forecast.last_named(account.today) {
            labels.extend(strip.ahead(account, (account.today.plus(1), until), self.unit, (gold, self.tiles), end));
        }
        labels
    }
}

const fn today_name(lang: Lang) -> &'static str {
    match lang {
        Lang::En => "Today",
        Lang::Id => "Hari ini",
    }
}

/// The strip of day names beside a floor.
pub(crate) struct DayStrip {
    across: f64,
    along: f64,
    rule: LabelRule,
    lang: Lang,
}

impl DayStrip {
    pub(crate) fn new(across: u32, along: u32, place: &Place) -> Self {
        Self { across: f64::from(across), along: f64::from(along.max(1)), rule: place.labels, lang: place.lang }
    }

    /// Where a tile lies on the strip, 0 to 1.
    fn part(&self, tile: f64) -> f64 {
        (tile / self.across / self.along).clamp(0.0, 1.0)
    }

    /// The part of the strip a name needs.
    fn need(&self, text: &str) -> f64 {
        let columns = match self.rule {
            LabelRule::Beside { letter, air } => {
                f64::from(u16::try_from(text.chars().count()).unwrap_or(99)) * letter + air
            }
            LabelRule::Below { rows } => rows,
        };
        columns / self.along
    }

    /// The days from `days.0` to `days.1`, each one pace wide, on the tiles from `gold.0` to `gold.1`. None starts before
    /// `taken`.
    pub(crate) fn ahead(
        &self,
        account: &Account,
        days: (Day, Day),
        unit: Micros,
        gold: (u32, u32),
        taken: f64,
    ) -> Vec<Label> {
        let Some(pace) = account.pace.filter(|p| p.is_positive()) else { return Vec::new() };
        let day_tiles = pace.get() as f64 / unit.get() as f64;
        let (first, gold_ends) = (f64::from(gold.0), self.part(f64::from(gold.1)));
        let at = |days: i32| self.part(first + day_tiles * f64::from(days)).min(gold_ends);
        // Days too narrow for a name are named in steps of 2 days, then weeks.
        let wide = self.need("Wed 30");
        let columns = day_tiles / self.across / self.along;
        let step = [1, 2, 7, 14, 28, 56, 112].into_iter().find(|&n| columns * f64::from(n) >= wide).unwrap_or(364);
        let last = days.1.since(days.0);
        let mut labels = Vec::new();
        let mut ahead = 0;
        while ahead <= last {
            let next = ahead.saturating_add(step - 1).min(last);
            let (from, to) = (days.0.plus(ahead), days.0.plus(next));
            let start = at(ahead).max(taken).min(1.0);
            let end = at(next + 1).max(start);
            let text = match step {
                _ if end - start < wide => String::new(),
                _ if from == account.today => today_name(self.lang).to_owned(),
                1 | 2 => from.short(self.lang),
                _ => from.date(self.lang),
            };
            let when = if from == account.today { When::Today } else { When::Future };
            labels.push(Label { when, from, to, start, end, short: text.clone(), text });
            ahead += step;
        }
        // The last day is the one that matters. When its stretch is too narrow, it shares the name of the day before.
        if let [.., before, last] = &mut labels[..]
            && last.text.is_empty()
            && step == 1
            && !before.text.is_empty()
        {
            let both = format!("{}, {}", before.text, last.from.short(self.lang));
            let name = if self.need(&both) <= last.end - before.start { both } else { last.from.short(self.lang) };
            (before.to, before.end) = (last.to, last.end);
            (before.text, before.short) = (name.clone(), name);
            labels.pop();
        }
        labels
    }
}

fn door(tiles: u32, along: u32, across: u32, place: &Place) -> Option<Rect> {
    let lane = across * 2;
    let free_lanes = along / 2 - tiles.div_ceil(lane);
    let used = (tiles % lane).div_ceil(2);
    let whole = (tiles.div_ceil(lane) * 2, 0, free_lanes * 2, across);
    // The end of the last lane together with the empty lanes behind it.
    let end = if used > 0 { (tiles / lane * 2, used, free_lanes * 2 + 2, across - used) } else { whole };
    let best = if end.2 * end.3 > whole.2 * whole.3 { end } else { whole };
    if best.2 < place.door.0 || best.3 < place.door.1 {
        return None;
    }
    let (x, y, w, h) = best;
    Some(match place.way {
        Way::Columns => Rect { x, y, w, h },
        Way::Rows => Rect { x: y, y: x, w: h, h: w },
    })
}

struct Ranked {
    key: KeyId,
    slot: Slot,
    amount: Micros,
}

/// Keys by what they spent, largest first; equal keys by id, so the picture never flickers. The sum without a key is last.
fn rank(spends: &[Spend]) -> Vec<Ranked> {
    let mut keys: BTreeMap<KeyId, Ranked> = BTreeMap::new();
    for s in spends.iter().filter(|s| s.amount.is_positive()) {
        let entry = keys.entry(s.key).or_insert(Ranked { key: s.key, slot: s.slot, amount: Micros::ZERO });
        entry.amount = entry.amount.saturating_add(s.amount);
    }
    let mut keys: Vec<_> = keys.into_values().collect();
    keys.sort_by_key(|k| (k.key == UNNAMED, std::cmp::Reverse(k.amount), k.key));
    keys
}

/// A label for the days from `from` to `to`; `from` is `None` when it includes everything before `first`.
fn name(from: Option<Day>, to: Option<Day>, first: Day, start: f64, end: f64, lang: Lang) -> Label {
    let last = to.unwrap_or(first.plus(-1));
    let (when, text, short) = match from {
        None => {
            let day = last.plus(1).date(lang);
            let text = if lang == Lang::En { format!("Before {day}") } else { format!("Sebelum {day}") };
            // Beside a tall floor there is room for one word.
            (When::Before, text, if lang == Lang::En { "Earlier" } else { "Dulu" }.to_owned())
        }
        Some(day) if day == last => (When::Past, day.short(lang), day.short(lang)),
        Some(day) => {
            let (a, b) = (day.short(lang), last.short(lang));
            let (short_a, short_b) = (day.ymd().2, last.ymd().2);
            if last.since(day) == 1 {
                (When::Past, format!("{a}, {b}"), format!("{short_a}, {short_b}"))
            } else {
                let to = if lang == Lang::En { "to" } else { "s.d." };
                (When::Past, format!("{a} {to} {b}"), format!("{short_a}\u{2013}{short_b}"))
            }
        }
    };
    Label { when, from: from.unwrap_or(last), to: last, start, end, text, short }
}

/// `17\u{2013}22 Dec`, or `28 Nov\u{2013}3 Dec` across months.
fn span(from: Day, to: Day, lang: Lang) -> String {
    if from == to {
        from.short(lang)
    } else if from.ymd().1 == to.ymd().1 {
        format!("{}\u{2013}{}", from.ymd().2, to.date(lang))
    } else {
        format!("{}\u{2013}{}", from.date(lang), to.date(lang))
    }
}

fn join(into: &mut Label, next: &Label, first: Day, lang: Lang) {
    let from = (into.when != When::Before).then_some(into.from);
    *into = name(from, Some(next.to), first, into.start, next.end, lang);
}

/// The account of the design samples: Rp 390.472 of credit, six keys, Wednesday 23 December 2026.
#[cfg(any(test, feature = "png"))]
pub(crate) fn sample() -> Account {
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
    let spends = days
        .iter()
        .zip(-6..)
        .flat_map(|(parts, ago)| {
            parts.iter().map(move |&(key, amount)| Spend {
                key,
                slot: Slot(u32::try_from(key - 1).unwrap_or(0)),
                day: today.plus(ago),
                amount: Micros::rupiah(amount),
            })
        })
        .collect();
    Account {
        today,
        from: today.plus(-6),
        spends,
        balance: Micros::rupiah(202_268),
        held: Micros::rupiah(2_880),
        pace: Some(Micros::rupiah(26_886)),
    }
}

#[cfg(test)]
#[path = "floor_tests.rs"]
mod tests;
