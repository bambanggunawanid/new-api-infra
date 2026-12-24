use std::collections::BTreeSet;

use proptest::prelude::*;

use super::*;
use crate::lay::outline;

fn rp(amount: i64) -> Micros {
    Micros::rupiah(amount)
}

fn cells(rects: &[Rect]) -> impl Iterator<Item = (u32, u32)> + '_ {
    rects.iter().flat_map(|r| (r.x..r.x + r.w).flat_map(move |x| (r.y..r.y + r.h).map(move |y| (x, y))))
}

fn texts(floor: &Floor) -> Vec<&str> {
    floor.labels.iter().map(|l| l.text.as_str()).collect()
}

/// The promises of the floor, for any data.
fn check(account: &Account, place: &Place) -> Floor {
    let floor = Floor::lay(account, place);
    let (w, h) = floor.size();

    // Every tile of the floor exactly once: runs, held, free, bare.
    let areas = floor.runs.iter().map(|r| &r.area).chain([&floor.held, &floor.free, &floor.bare]);
    let mut seen = BTreeSet::new();
    let mut at = 0;
    for area in areas {
        assert_eq!(area.start, at, "areas follow each other");
        assert!(area.rects.len() <= 5);
        assert_eq!(area.rects.iter().map(|r| r.tiles()).sum::<u32>(), area.tiles);
        for cell in cells(&area.rects) {
            assert!(cell.0 < w && cell.1 < h && seen.insert(cell), "{cell:?} twice or outside {w}x{h}");
        }
        at += area.tiles;
    }
    assert_eq!(seen.len(), usize::try_from(w * h).unwrap());

    // Tiles are the money divided by the unit, rounded, and never more than allowed.
    let total = account.total();
    assert_eq!(floor.tiles, tile_count(total, floor.unit));
    assert!(floor.tiles <= place.max_tiles);
    let exact = |amount: Micros| amount.get() as f64 * f64::from(floor.tiles) / total.get().max(1) as f64;
    let kinds = u32::try_from(floor.legend.len()).unwrap();
    for entry in &floor.legend {
        assert!(entry.tiles > 0 || floor.tiles < kinds, "{entry:?} vanished");
        assert!(entry.tiles <= 1 || f64::from(entry.tiles) < exact(entry.amount) + 1.0 + 1e-6);
        let laid = match entry.fill {
            Fill::Held => floor.held.tiles,
            Fill::Gold => floor.free.tiles,
            fill => floor.runs.iter().filter(|r| r.fill == fill && r.key == entry.key).map(|r| r.area.tiles).sum(),
        };
        assert_eq!(laid, entry.tiles, "{:?}", entry.fill);
    }
    let sum = floor.legend.iter().fold(Micros::ZERO, |sum, s| sum.saturating_add(s.amount));
    assert_eq!(sum, total, "the legend adds up to the money");
    assert!(floor.legend.iter().filter(|s| s.key.is_some()).count() <= OWN_PATTERNS + 1);

    // Time order, and the day strip has no gaps in the past and no overlap anywhere.
    assert!(floor.runs.windows(2).all(|r| r[0].day <= r[1].day));
    for pair in floor.labels.windows(2) {
        assert!(pair[0].end <= pair[1].start + 1e-9, "{pair:?}");
        assert!(pair[0].to < pair[1].from || pair[0].when == When::Before, "{pair:?}");
    }
    for label in &floor.labels {
        assert!(0.0 <= label.start && label.start <= label.end && label.end <= 1.0, "{label:?}");
    }
    assert_eq!(floor.labels.iter().filter(|l| l.when == When::Today).count(), 1);

    // The door is bare floor and large enough.
    if let Some(door) = floor.door {
        let bare: BTreeSet<_> = cells(&floor.bare.rects).collect();
        assert!(cells(&[door]).all(|c| bare.contains(&c)), "{door:?}");
        let (along, across) = if place.way == Way::Columns { (door.w, door.h) } else { (door.h, door.w) };
        assert!(along >= place.door.0 && across >= place.door.1);
    }
    if let Some(gold) = floor.plain_gold() {
        let free: BTreeSet<_> = cells(&floor.free.rects).collect();
        assert!(cells(&[gold]).all(|c| free.contains(&c)));
    }
    outline(&floor.free.rects);
    floor
}

#[test]
fn golden_desktop() {
    let account = sample();
    let floor = check(&account, &Place::desktop(&account));
    assert_eq!((floor.unit, floor.tiles, floor.size()), (rp(1_000), 390, (40, 10)));
    let legend: Vec<_> = floor.legend.iter().map(|s| (s.fill.id(), s.amount, s.tiles)).collect();
    let want = [
        ("t0", 119_920, 120),
        ("t1", 48_900, 49),
        ("t2", 15_243, 15),
        ("t3", 4_141, 4),
        ("held", 2_880, 3),
        ("gold", 199_388, 199),
    ];
    assert_eq!(legend, want.map(|(id, amount, tiles)| (id.to_owned(), rp(amount), tiles)));
    assert_eq!(
        texts(&floor),
        [
            "Thu 17",
            "Fri 18",
            "Sat 19 to Mon 21",
            "Tue 22",
            "Today",
            "Thu 24",
            "Fri 25",
            "Sat 26",
            "Sun 27",
            "Mon 28",
            "Tue 29",
            "Wed 30",
        ]
    );
    assert_eq!(floor.forecast.sentence(Lang::En), "At this week\u{2019}s pace it lasts to Wednesday 30 December.");
    // The first day: 14 tiles of the largest key, then the others.
    assert_eq!(floor.runs[0].area.rects, [Rect { x: 0, y: 0, w: 2, h: 7 }]);
    assert_eq!(floor.door, Some(Rect { x: 38, y: 5, w: 2, h: 5 }));
}

#[test]
fn quiet_days_share_a_name() {
    let mut account = sample();
    // 40 tiles for Thursday to Sunday on a floor with room for one name.
    account.spends.retain(|s| s.key == 1 && s.day != account.today);
    account.spends.iter_mut().for_each(|s| s.amount = rp(if s.day.ymd().2 > 20 { 60_000 } else { 20_000 }));
    let floor =
        check(&account, &Place { labels: LabelRule::Beside { letter: 0.2, air: 0.4 }, ..Place::desktop(&account) });
    assert_eq!(texts(&floor)[..4], ["Thu 17", "Fri 18", "Sat 19", "Sun 20"]);
    let floor =
        check(&account, &Place { labels: LabelRule::Beside { letter: 0.24, air: 0.6 }, ..Place::desktop(&account) });
    assert_eq!(texts(&floor)[..4], ["Thu 17, Fri 18", "Sat 19, Sun 20", "Mon 21", "Tue 22"]);
    // In a narrow terminal the whole week shares one stretch.
    let narrow = check(&sample(), &Place::terminal(56, 6));
    assert_eq!(texts(&narrow)[..2], ["17\u{2013}22 Dec", "Today"]);
}

#[test]
fn golden_phone() {
    let floor = check(&sample(), &Place::phone());
    assert_eq!((floor.unit, floor.tiles, floor.size()), (rp(2_000), 195, (14, 14)));
    assert_eq!(texts(&floor)[..4], ["Thu 17, Fri 18", "Sat 19 to Mon 21", "Tue 22", "Today"]);
    assert_eq!(floor.labels[1].short, "19\u{2013}21");
    // Every name has the height of a line, and the days ahead begin below the name of today.
    assert!(floor.labels.iter().filter(|l| !l.short.is_empty()).all(|l| (l.end - l.start) * 14.0 > 1.09));
    let id = Floor::lay(&sample(), &Place::phone().in_language(Lang::Id));
    assert!(id.labels.iter().any(|l| l.text == "Hari ini"));
    assert!(id.labels.iter().any(|l| l.text == "Sab 19 s.d. Sen 21"));
}

#[test]
fn new_accounts() {
    let mut account = Account { spends: vec![], balance: Micros::ZERO, held: Micros::ZERO, pace: None, ..sample() };
    account.from = account.today;
    let empty = check(&account, &Place::desktop(&account));
    assert_eq!((empty.tiles, empty.unit, empty.forecast), (0, rp(10), Forecast::Empty));
    assert!(empty.door.is_some() && empty.legend.is_empty());

    account.balance = rp(100_000);
    let first = check(&account, &Place::desktop(&account));
    assert_eq!((first.tiles, first.unit), (200, rp(500)));
    assert_eq!(texts(&first), ["Today"]);
    assert_eq!(first.forecast.sentence(Lang::En), "Too early to say how long it lasts.");

    // Less than one tile is still one tile.
    account.balance = Micros::new(1);
    assert_eq!(check(&account, &Place::phone()).tiles, 1);
}

/// Spending that is only known as a sum never takes a pattern of its own, however large it is.
#[test]
fn a_sum_without_a_key_is_other_keys() {
    let mut account = sample();
    let before = Spend { key: UNNAMED, slot: Slot(0), day: account.from.plus(-1), amount: rp(900_000) };
    account.spends.push(before);
    let floor = check(&account, &Place::desktop(&account));
    let other = floor.legend.iter().find(|s| s.fill == Fill::Other).unwrap();
    assert_eq!((other.key, other.keys, other.amount), (None, 0, rp(900_000)));
    assert_eq!(floor.legend.iter().filter(|s| s.key.is_some()).count(), OWN_PATTERNS);
    assert_eq!(floor.labels[0].when, When::Before);
}

#[test]
fn many_keys_become_other_keys() {
    let mut account = sample();
    account.spends = (0..200)
        .map(|n| Spend {
            key: n,
            slot: Slot(u32::try_from(n).unwrap()),
            day: account.today,
            amount: rp(1_000 + n * 10),
        })
        .collect();
    let floor = check(&account, &Place::desktop(&account));
    let ids: Vec<_> = floor.legend.iter().map(|s| (s.key, s.keys)).collect();
    assert_eq!(
        ids,
        [(Some(199), 1), (Some(198), 1), (Some(197), 1), (Some(196), 1), (None, 196), (None, 0), (None, 0)]
    );
    assert_eq!(floor.legend[4].fill, Fill::Other);
}

#[test]
fn older_spending_folds() {
    let mut account = sample();
    account.from = Day::from_ymd(2026, 12, 21);
    let floor = check(&account, &Place::desktop(&account));
    assert_eq!(texts(&floor)[..4], ["Before 21 Dec", "Mon 21", "Tue 22", "Today"]);
    assert_eq!(account.table()[0].day, None);
    assert_eq!(account.table()[0].total, rp(61_364));
    assert_eq!(account.table().len(), 4);
}

#[test]
fn the_first_day_shown() {
    let today = Day::from_ymd(2026, 12, 23);
    let day = |ago: i32| Some(today.plus(-ago));
    for (credit, top_up, ago) in [
        (None, None, 6),
        (day(90), day(6), 6),
        (day(90), day(2), 6),
        (day(3), day(3), 3),
        (day(0), day(0), 0),
        (day(90), day(20), 20),
        (day(90), day(80), 30),
    ] {
        assert_eq!(first_day(today, credit, top_up), today.plus(-ago), "{credit:?} {top_up:?}");
    }
}

#[test]
fn forecasts() {
    let today = Day::from_ymd(2026, 12, 23);
    let f = |balance, pace: Option<i64>| Forecast::new(rp(balance), pace.map(rp), today);
    assert_eq!(f(0, Some(10)), Forecast::Empty);
    assert_eq!(f(10, None), Forecast::TooEarly);
    assert_eq!(f(10, Some(0)), Forecast::Quiet);
    assert_eq!(f(10, Some(100)), Forecast::Until(today));
    assert_eq!(f(202_268, Some(26_886)), Forecast::Until(Day::from_ymd(2026, 12, 30)));
    assert_eq!(f(999_999_999, Some(1)), Forecast::OverAMonth);
    for forecast in [f(0, None), f(1, None), f(1, Some(0)), f(1, Some(1)), f(1_000, Some(1))] {
        assert_ne!(forecast.sentence(Lang::En), forecast.sentence(Lang::Id));
    }
}

#[test]
fn a_door_opens_when_there_is_room() {
    let account = sample();
    let longer = check(&account, &Place { min_along: 44, ..Place::desktop(&account) });
    assert_eq!(longer.door, Some(Rect { x: 40, y: 0, w: 4, h: 10 }));
    // On the phone the last course has one bare tile, which is no door.
    assert_eq!((check(&account, &Place::phone()).bare.tiles, check(&account, &Place::phone()).door), (1, None));
}

#[test]
fn the_data_travels_as_json() {
    let account = sample();
    let text = serde_json::to_string(&account).unwrap();
    assert_eq!(serde_json::from_str::<Account>(&text).unwrap(), account);
    let floor = Floor::lay(&account, &Place::phone());
    assert!(serde_json::to_string(&floor).unwrap().contains("\"unit\":2000000000"));
}

fn any_account() -> impl Strategy<Value = Account> {
    let spend = (0i64..200, 0i32..40, prop_oneof![0i64..2_000, 0i64..=50_000_000]);
    (
        prop::collection::vec(spend, 0..300),
        prop_oneof![Just(0i64), 0i64..100_000, 0i64..=999_999_999],
        0i64..=1_000_000,
        0i32..31,
        prop::option::of(0i64..=5_000_000),
        -200_000i32..200_000,
    )
        .prop_map(|(spends, balance, held, days, pace, today)| {
            let today = Day(today);
            Account {
                today,
                from: today.plus(-days),
                spends: spends
                    .into_iter()
                    .map(|(key, ago, amount)| Spend {
                        key,
                        slot: Slot(u32::try_from(key).unwrap()),
                        day: today.plus(-ago),
                        amount: rp(amount),
                    })
                    .collect(),
                balance: rp(balance),
                held: rp(held),
                pace: pace.map(rp),
            }
        })
}

proptest! {
    #[test]
    fn any_money_lies_well(account in any_account(), columns in 8u32..220, rows in 1u32..20) {
        check(&account, &Place::desktop(&account));
        check(&account, &Place::phone());
        check(&account, &Place::money(10));
        check(&account, &Place::terminal(columns, rows));
    }

    /// Hostile numbers: nothing panics, whatever a caller sends.
    #[test]
    fn wrong_data_never_panics(
        spends in prop::collection::vec((any::<i64>(), any::<u32>(), any::<i32>(), any::<i64>()), 0..20),
        balance in any::<i64>(), held in any::<i64>(), pace in prop::option::of(any::<i64>()),
        today in any::<i32>(), from in any::<i32>(), across in any::<u32>(), most in any::<u32>(), along in any::<u32>(),
    ) {
        let account = Account {
            today: Day(today), from: Day(from),
            spends: spends.into_iter().map(|(key, slot, day, amount)| Spend { key, slot: Slot(slot), day: Day(day), amount: Micros::new(amount) }).collect(),
            balance: Micros::new(balance), held: Micros::new(held), pace: pace.map(Micros::new),
        };
        let place = Place { across, max_tiles: most, min_along: along, ..Place::phone() };
        let floor = Floor::lay(&account, &place);
        prop_assert!(floor.tiles <= MOST_TILES);
        let _ = account.table();
    }
}
