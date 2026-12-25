//! A week as it could be, for an account that has none yet. The page says that it is an example.

use blance_common::{Id, Key, Ms, Zone};
use blance_money::Micros;
use blance_shapes::{Floor, FloorCredit, FloorDay, FloorKey, FloorSpend};

/// Name and tile of the keys.
const KEYS: [(&str, &str, u32); 3] = [
    ("key_AQe1j5hefCAaEsYJ", "production-backend", 0),
    ("key_auFbMojDSB93mdbr", "batch-import", 1),
    ("key_OvV5KPIkpsd2su4N", "staging", 2),
];
/// What each of them spent on each day, whole rupiah.
const DAYS: [[i64; 3]; 7] = [
    [14_100, 0, 5_141],
    [24_600, 0, 6_503],
    [6_900, 0, 0],
    [4_120, 0, 0],
    [27_100, 26_049, 3_400],
    [24_900, 22_851, 1_849],
    [18_200, 0, 2_491],
];
const OPENING: i64 = 140_472;
const CREDIT: i64 = 250_000;

/// The floor of the example, ending today.
pub(super) fn week(zone: &Zone, now: Ms) -> Floor {
    let ids: Vec<Id<Key>> = KEYS.iter().filter_map(|key| key.0.parse().ok()).collect();
    let spent: i64 = DAYS.iter().flatten().sum();
    let start = zone.day_start_plus(now, -6);
    let day = |(n, amounts): (i32, &[i64; 3])| {
        let starts_at = zone.day_start_plus(start, n);
        let part = |(key_id, amount): (&Id<Key>, &i64)| FloorSpend {
            key_id: *key_id,
            amount_idr_micro: Micros::rupiah(*amount),
        };
        let spent = ids.iter().zip(amounts).filter(|(_, amount)| **amount > 0).map(part).collect();
        FloorDay { date: blance_views::date(zone, starts_at), starts_at, spent }
    };
    let pace = Micros::rupiah(spent / 7);
    let left = Micros::rupiah(OPENING + CREDIT - spent);
    let lasts = i32::try_from(left.get() / pace.get().max(1)).unwrap_or(0);
    let key = |(id, (_, name, tile)): (&Id<Key>, &(&str, &str, u32))| FloorKey {
        id: *id,
        name: (*name).to_owned(),
        tile: *tile,
    };
    Floor {
        start,
        now,
        time_zone: zone.name().to_owned(),
        opening_idr_micro: Micros::rupiah(OPENING),
        credits: vec![FloorCredit { at: start, amount_idr_micro: Micros::rupiah(CREDIT) }],
        before_idr_micro: Micros::ZERO,
        days: (0..).zip(&DAYS).map(day).collect(),
        held_idr_micro: Micros::ZERO,
        running_requests: 0,
        free_idr_micro: left,
        pace_idr_micro: pace,
        lasts_until: Some(zone.day_start_plus(now, lasts)),
        too_early: false,
        keys: ids.iter().zip(&KEYS).map(key).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_example_adds_up_on_any_day() {
        for now in ["2026-12-23T16:54:30+07:00", "2027-03-01T00:00:00+07:00"] {
            let floor = week(&Zone::jakarta(), Ms::parse(now).unwrap());
            assert_eq!(floor.difference(), Micros::ZERO);
            assert_eq!((floor.days.len(), floor.keys.len()), (7, 3));
            assert_eq!(floor.days[6].date, now[..10]);
        }
    }
}
