//! The floor of tiles, from the server's facts to what `blance-tiles` lays. The command line, the desktop app and the bot
//! use the same step, so they show the same picture.

use blance_common::{Id, Key as KeyRef, Ms, Zone};
use blance_shapes::Floor;
use blance_tiles::{Account, Day, Slot, Spend, UNNAMED};

/// Money by key and day, ready to be laid, and which key each number stands for.
#[derive(Clone, Debug, PartialEq)]
pub struct Drawn {
    pub account: Account,
    keys: Vec<(Id<KeyRef>, String)>,
}

impl Drawn {
    /// No amount is changed or added up here.
    pub fn new(floor: &Floor, zone: &Zone) -> Self {
        let from = day_of(floor.start, zone);
        let mut spends = Vec::new();
        if floor.before_idr_micro.is_positive() {
            spends.push(Spend { key: UNNAMED, slot: Slot(0), day: from.plus(-1), amount: floor.before_idr_micro });
        }
        for day in &floor.days {
            let on = parse_day(&day.date).unwrap_or_else(|| day_of(day.starts_at, zone));
            for spent in &day.spent {
                let found = floor.keys.iter().enumerate().find(|(_, key)| key.id == spent.key_id);
                let named = found.and_then(|(at, key)| Some((i64::try_from(at).ok()?, Slot(key.tile))));
                let (key, slot) = named.unwrap_or((UNNAMED, Slot(0)));
                spends.push(Spend { key, slot, day: on, amount: spent.amount_idr_micro });
            }
        }
        let account = Account {
            today: day_of(floor.now, zone),
            from,
            spends,
            balance: floor.held_idr_micro + floor.free_idr_micro,
            held: floor.held_idr_micro,
            pace: (!floor.too_early).then_some(floor.pace_idr_micro),
        };
        Self { account, keys: floor.keys.iter().map(|k| (k.id, k.name.clone())).collect() }
    }

    /// The name of the key with this number.
    pub fn name(&self, key: i64) -> Option<&str> {
        usize::try_from(key).ok().and_then(|at| self.keys.get(at)).map(|(_, name)| name.as_str())
    }

    /// The id of the key with this number.
    pub fn id(&self, key: i64) -> Option<Id<KeyRef>> {
        usize::try_from(key).ok().and_then(|at| self.keys.get(at)).map(|(id, _)| *id)
    }
}

/// The calendar day of a moment in the account's zone.
pub fn day_of(at: Ms, zone: &Zone) -> Day {
    let day = zone.civil(at);
    let part = |n: i8| u32::try_from(n).unwrap_or(1);
    Day::from_ymd(i32::from(day.year), part(day.month), part(day.day))
}

/// `2026-12-23`
pub fn parse_day(date: &str) -> Option<Day> {
    let mut parts = date.splitn(3, '-');
    let (year, month, day) = (parts.next()?, parts.next()?, parts.next()?);
    let day = Day::from_ymd(year.parse().ok()?, month.parse().ok()?, day.parse().ok()?);
    // What does not exist, such as 30 February, comes back as another date.
    (day.iso() == date).then_some(day)
}

#[cfg(test)]
mod tests {
    use blance_money::Micros;
    use blance_shapes::{FloorDay, FloorKey, FloorSpend};

    use super::*;

    #[test]
    fn the_floor_keeps_every_rupiah() {
        let (known, unknown) = ("key_7Kq2mZ0aBcDeFgHi".parse().unwrap(), "key_7Kq2mZ0aBcDeFgHj".parse().unwrap());
        let zone = Zone::jakarta();
        let now = Ms::parse("2026-12-23T09:54:30Z").unwrap();
        let spent = |key_id, rupiah| FloorSpend { key_id, amount_idr_micro: Micros::rupiah(rupiah) };
        let floor = Floor {
            start: now.minus(std::time::Duration::from_secs(86_400)),
            now,
            time_zone: zone.name().into(),
            opening_idr_micro: Micros::rupiah(100),
            credits: vec![],
            before_idr_micro: Micros::rupiah(7),
            days: vec![FloorDay {
                date: "2026-12-23".into(),
                starts_at: now,
                spent: vec![spent(known, 40), spent(unknown, 3)],
            }],
            held_idr_micro: Micros::rupiah(5),
            running_requests: 1,
            free_idr_micro: Micros::rupiah(45),
            pace_idr_micro: Micros::rupiah(6),
            lasts_until: None,
            too_early: true,
            keys: vec![FloorKey { id: known, name: "ci".into(), tile: 3 }],
        };
        assert_eq!(floor.difference(), Micros::ZERO, "the example itself adds up");
        let drawn = Drawn::new(&floor, &zone);
        assert_eq!(drawn.account.total(), Micros::rupiah(100));
        assert_eq!((drawn.account.balance, drawn.account.pace), (Micros::rupiah(50), None));
        assert_eq!(drawn.account.today.iso(), "2026-12-23");
        assert_eq!((drawn.name(0), drawn.id(0)), (Some("ci"), Some(known)));
        assert_eq!((drawn.name(UNNAMED), drawn.id(1)), (None, None));
    }

    #[test]
    fn a_date_that_does_not_exist_is_refused() {
        assert_eq!(parse_day("2026-12-23").map(Day::iso).as_deref(), Some("2026-12-23"));
        for wrong in ["2026-02-30", "2026-12", "x", "2026-13-01"] {
            assert_eq!(parse_day(wrong), None, "{wrong}");
        }
    }
}
