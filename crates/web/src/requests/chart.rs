//! The drawing above the list: requests by hour or by day, in the colours of the keys that asked.

use blance_common::Zone;
use blance_views::{Bar, DaySum, KeyUse, KeysUsed, ModelUse};
use serde::Serialize;

/// One column.
#[derive(Clone, Default, Serialize)]
pub(super) struct Hour {
    requests: u64,
    failed: u64,
    by: Vec<u64>,
}

/// Where a month begins in the drawing.
#[derive(Serialize)]
pub(super) struct Month {
    x: String,
    name: String,
}

/// A number, or the word for a pattern that belongs to no key.
#[derive(Serialize)]
#[serde(untagged)]
enum Tile {
    Key(u32),
    Word(&'static str),
}

#[derive(Serialize)]
pub(super) struct SkyKey {
    name: String,
    tile: Tile,
    requests: u64,
}

#[derive(Serialize)]
pub(super) struct Model {
    name: String,
    requests: u64,
    by: Vec<(u32, u64)>,
}

/// Columns by day, for a period of more than a month.
pub(super) fn by_day(bars: &[Bar], used: KeysUsed) -> Vec<Hour> {
    columns(bars, used).collect()
}

/// Columns by hour: 24 for each day, so that column and time of day belong together. In the night in which clocks go back
/// one hour comes twice and its column holds both; where they go forward one column stays empty. The day on which an
/// account was made begins at midnight too.
pub(super) fn by_hour(bars: &[Bar], used: KeysUsed, days: &[DaySum], zone: &Zone) -> Vec<Hour> {
    let mut hours = vec![Hour::default(); days.len() * 24];
    for (bar, column) in bars.iter().zip(columns(bars, used)) {
        let day = days.partition_point(|day| day.starts_at <= bar.at).checked_sub(1);
        let place = day.map(|day| day * 24 + usize::try_from(zone.civil(bar.at).hour).unwrap_or(0));
        if let Some(hour) = place.and_then(|place| hours.get_mut(place)) {
            hour.requests += column.requests;
            hour.failed += column.failed;
            hour.by.resize(column.by.len().max(hour.by.len()), 0);
            hour.by.iter_mut().zip(column.by).for_each(|(sum, more)| *sum += more);
        }
    }
    hours
}

/// The bars with the requests of each key, and the rest as one more.
fn columns(bars: &[Bar], used: KeysUsed) -> impl Iterator<Item = Hour> {
    let has_rest = has_rest(&used, bars.iter().map(|bar| bar.requests).sum());
    bars.iter().zip(used.bars).map(move |(bar, mut by)| {
        if has_rest {
            by.push(bar.requests.saturating_sub(by.iter().sum()));
        }
        Hour { requests: bar.requests, failed: bar.failed, by }
    })
}

fn has_rest(used: &KeysUsed, sent: u64) -> bool {
    used.keys.iter().map(|key| key.requests).sum::<u64>() < sent
}

/// The legend.
pub(super) fn sky_keys(used: &KeysUsed, sent: u64) -> Vec<SkyKey> {
    let named: u64 = used.keys.iter().map(|key| key.requests).sum();
    let key = |key: &KeyUse| SkyKey { name: key.name.clone(), tile: Tile::Key(key.tile), requests: key.requests };
    let mut keys: Vec<SkyKey> = used.keys.iter().map(key).collect();
    if has_rest(used, sent) {
        keys.push(SkyKey { name: "Other keys".to_owned(), tile: Tile::Word("other"), requests: sent - named });
    }
    keys
}

/// Names for the first days of the months, without those that would touch the edge or each other.
pub(super) fn months(bars: &[Bar], zone: &Zone) -> Vec<Month> {
    let mut months = Vec::new();
    for (n, bar) in bars.iter().enumerate() {
        let day = zone.civil(bar.at);
        // From a year on only every third month has room.
        let has_room = bars.len() < 200 || day.month % 3 == 1;
        if day.day == 1 && has_room && (n * 100) / bars.len().max(1) < 94 {
            let name = blance_common::month_name(day.month).get(..3).unwrap_or_default().to_owned();
            let x = format!("{:.2}%", n as f64 * 100.0 / bars.len() as f64);
            months.push(Month { x, name: if day.month == 1 { format!("{name} {}", day.year) } else { name } });
        }
    }
    months
}

pub(super) fn model(of: ModelUse) -> Model {
    let by = of.by.iter().map(|part| (part.tile, part.requests)).collect();
    Model { name: of.name, requests: of.requests, by }
}

#[cfg(test)]
mod tests {
    use blance_common::Ms;
    use blance_money::Micros;
    use blance_shapes::Usage;

    use super::*;

    /// One request at each of these moments, drawn in a zone whose days begin at `starts`.
    fn drawn(zone: &str, starts: &[&str], asked: &[&str]) -> Vec<(usize, u64)> {
        let at = |text: &str| Ms::parse(text).unwrap();
        let day =
            |start: &&str| DaySum { date: String::new(), starts_at: at(start), usage: Usage::default(), refused: 0 };
        let bar = |text: &&str| Bar { at: at(text), requests: 1, failed: 0, cost_idr_micro: Micros::ZERO };
        let bars: Vec<Bar> = asked.iter().map(bar).collect();
        let used = KeysUsed { keys: Vec::new(), bars: vec![Vec::new(); bars.len()] };
        let days: Vec<DaySum> = starts.iter().map(day).collect();
        let hours = by_hour(&bars, used, &days, &Zone::parse(zone).unwrap());
        assert_eq!(hours.len(), days.len() * 24);
        hours.iter().enumerate().filter(|(_, hour)| hour.requests > 0).map(|(n, hour)| (n, hour.requests)).collect()
    }

    #[test]
    fn a_column_is_the_hour_that_the_clock_shows_also_when_clocks_change() {
        // Back on Sunday, 1 November at 02:00: that day has 25 hours, and 01:00 comes twice.
        let starts = ["2026-11-01T04:00:00Z", "2026-11-02T05:00:00Z", "2026-11-03T05:00:00Z"];
        let asked = [
            "2026-11-01T05:00:00Z", // 01:00
            "2026-11-01T06:00:00Z", // 01:00 again
            "2026-11-03T04:00:00Z", // Monday 23:00
            "2026-11-03T15:00:00Z", // Tuesday 10:00
        ];
        assert_eq!(drawn("America/New_York", &starts, &asked), [(1, 2), (24 + 23, 1), (48 + 10, 1)]);
        // Forward on Sunday, 8 March at 02:00, an hour that this day does not have.
        let starts = ["2026-03-08T05:00:00Z", "2026-03-09T04:00:00Z"];
        let asked = ["2026-03-08T06:00:00Z", "2026-03-08T07:00:00Z", "2026-03-09T14:00:00Z"];
        assert_eq!(drawn("America/New_York", &starts, &asked), [(1, 1), (3, 1), (24 + 10, 1)]);
    }

    #[test]
    fn the_first_day_of_an_account_begins_at_midnight() {
        let asked = ["2026-12-22T09:00:00Z", "2026-12-22T17:00:00Z"];
        let starts = ["2026-12-21T17:00:00Z", "2026-12-22T17:00:00Z"];
        assert_eq!(drawn("Asia/Jakarta", &starts, &asked), [(16, 1), (24, 1)]);
    }
}
