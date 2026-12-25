use blance_common::{Id, Key as KeyRef, Zone};
use blance_money::Micros;
use blance_shapes::Floor;
use blance_tiles::{Account, Day, Slot, Spend, UNNAMED};

use super::when::day_of;

/// The floor as the tile engine wants it, and which key each of its small numbers stands for.
#[derive(Clone, Debug, PartialEq)]
pub struct Drawn {
    pub account: Account,
    keys: Vec<(Id<KeyRef>, String)>,
}

impl Drawn {
    /// The name of the key with this number on the floor.
    pub fn name(&self, key: i64) -> Option<&str> {
        self.at(key).map(|k| k.1.as_str())
    }

    /// The id of the key with this number on the floor.
    pub fn id(&self, key: i64) -> Option<Id<KeyRef>> {
        self.at(key).map(|k| k.0)
    }

    fn at(&self, key: i64) -> Option<&(Id<KeyRef>, String)> {
        usize::try_from(key).ok().and_then(|i| self.keys.get(i))
    }
}

/// Turns the server's facts into money per key and day, ready to be laid. No amount is changed or added up here.
pub fn draw(floor: &Floor, zone: &Zone) -> Drawn {
    let keys: Vec<(Id<KeyRef>, String)> = floor.keys.iter().map(|k| (k.id, k.name.clone())).collect();
    let from = day_of(floor.start, zone);
    let mut spends = Vec::new();
    if floor.before_idr_micro.is_positive() {
        spends.push(Spend { key: UNNAMED, slot: Slot(0), day: from.plus(-1), amount: floor.before_idr_micro });
    }
    for day in &floor.days {
        let on = day_from(&day.date).unwrap_or_else(|| day_of(day.starts_at, zone));
        for spent in &day.spent {
            let at = floor.keys.iter().position(|k| k.id == spent.key_id);
            let (key, slot) = match at.and_then(|i| Some((i64::try_from(i).ok()?, floor.keys.get(i)?.tile))) {
                Some((number, tile)) => (number, Slot(tile)),
                None => (UNNAMED, Slot(0)),
            };
            spends.push(Spend { key, slot, day: on, amount: spent.amount_idr_micro });
        }
    }
    let balance: Micros = floor.held_idr_micro + floor.free_idr_micro;
    let account = Account {
        today: day_of(floor.now, zone),
        from,
        spends,
        balance,
        held: floor.held_idr_micro,
        pace: (!floor.too_early).then_some(floor.pace_idr_micro),
    };
    Drawn { account, keys }
}

fn day_from(date: &str) -> Option<Day> {
    let mut parts = date.splitn(3, '-');
    let (year, month, day) = (parts.next()?, parts.next()?, parts.next()?);
    Some(Day::from_ymd(year.parse().ok()?, month.parse().ok()?, day.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_floor_keeps_every_rupiah() {
        let floor = crate::engine::demo::sample::floor();
        assert_eq!(floor.difference(), Micros::ZERO, "the sample itself must add up");
        let drawn = draw(&floor, &Zone::jakarta());
        let spent: Micros = drawn.account.spends.iter().map(|s| s.amount).sum();
        let sent: Micros = floor.days.iter().flat_map(|d| &d.spent).map(|s| s.amount_idr_micro).sum();
        assert_eq!(spent, sent + floor.before_idr_micro);
        assert_eq!(drawn.account.balance, floor.held_idr_micro + floor.free_idr_micro);
        assert_eq!(drawn.name(0), Some(floor.keys[0].name.as_str()));
        assert_eq!(drawn.name(UNNAMED), None);
    }
}
