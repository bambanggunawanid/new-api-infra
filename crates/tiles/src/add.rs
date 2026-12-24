use blance_money::{AmountError, MAX_AMOUNT, Micros};
use serde::Serialize;

use crate::day::Day;
use crate::floor::{Account, DayStrip, Forecast, Label, Place};
use crate::lay::{Area, Rect, Way};
use crate::share::{MOST_TILES, Steps, unit};

/// Why credit cannot be drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AddError {
    #[error(transparent)]
    Amount(#[from] AmountError),
}

/// Credit that is about to be added: the gold there is, and loose tiles behind it. The count is exact, because the
/// picture is a promise.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Adding {
    pub unit: Micros,
    pub way: Way,
    pub across: u32,
    pub along: u32,
    /// What is there now, laid.
    pub now: Area,
    /// What is added, loose. As long as a round unit allows it, tiles × unit is exactly the amount. Empty for less than one
    /// tile.
    pub added: Area,
    pub bare: Area,
    /// The days the money covers. Today comes first and counts as a whole day, as it does in the forecast: so the front
    /// edge of the gold lies in the day that the words name.
    pub labels: Vec<Label>,
    /// How long everything together lasts.
    pub forecast: Forecast,
}

impl Adding {
    pub fn lay(account: &Account, amount: Micros, place: &Place) -> Result<Self, AddError> {
        if !amount.is_positive() {
            return Err(AmountError::NotPositive.into());
        }
        if amount > MAX_AMOUNT {
            return Err(AmountError::TooLarge.into());
        }
        let balance = account.balance.minus_or_zero(Micros::ZERO);
        let whole = balance.saturating_add(amount);
        let across = place.across.clamp(1, MOST_TILES / 2);
        let most = place.max_tiles.clamp(2, MOST_TILES);
        // One tile less, because two rounded parts can be one tile longer than the rounded whole.
        let start = unit(whole, most - 1, Steps::Fine);
        let unit = exact_unit(start, amount).unwrap_or(start);
        let count = |amount: Micros| {
            u32::try_from((amount.get() + unit.get() / 2) / unit.get()).unwrap_or(MOST_TILES).min(MOST_TILES)
        };
        // Less than one tile is no tile: the words say it then.
        let (now, added) = (count(balance), if amount < unit { 0 } else { count(amount) });
        let tiles = now + added;
        let along = (tiles.div_ceil(across * 2) * 2).max(place.min_along.min(MOST_TILES / across).next_multiple_of(2));
        let forecast = Forecast::new(whole, account.pace, account.today);
        let strip = DayStrip::new(across, along, place);
        let labels = forecast
            .last_named(account.today)
            .map_or_else(Vec::new, |last| strip.ahead(account, (account.today, last), unit, (0, tiles), 0.0));
        Ok(Self {
            unit,
            way: place.way,
            across,
            along,
            now: Area::new(0, now, across, place.way),
            added: Area::new(now, added, across, place.way),
            bare: Area::new(tiles, (along * across).saturating_sub(tiles), across, place.way),
            labels,
            forecast,
        })
    }

    /// The largest rectangle of the gold that is there now, across the whole floor: the present balance may stand on it.
    pub fn plain_gold(&self) -> Option<Rect> {
        let lanes = self.now.tiles / (self.across * 2);
        (lanes > 0).then(|| match self.way {
            Way::Columns => Rect { x: 0, y: 0, w: lanes * 2, h: self.across },
            Way::Rows => Rect { x: 0, y: 0, w: self.across, h: lanes * 2 },
        })
    }

    /// The last covered day, for the words beside a preset amount.
    pub fn until(&self) -> Option<Day> {
        match self.forecast {
            Forecast::Until(day) => Some(day),
            _ => None,
        }
    }

    pub const fn size(&self) -> (u32, u32) {
        match self.way {
            Way::Columns => (self.along, self.across),
            Way::Rows => (self.across, self.along),
        }
    }
}

/// The next larger round amount that divides `amount`, if that leaves at least ten tiles.
fn exact_unit(start: Micros, amount: Micros) -> Option<Micros> {
    let mut power = Micros::rupiah(1).get();
    while power <= amount.get() / 10 {
        for step in [10, 20, 25, 50] {
            let unit = power * step;
            if unit >= start.get() && amount.get() % unit == 0 && amount.get() / unit >= 10 {
                return Some(Micros::new(unit));
            }
        }
        power *= 10;
    }
    None
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::floor::sample;

    #[test]
    fn a_hundred_thousand_is_a_hundred_loose_tiles() {
        let adding = Adding::lay(&sample(), Micros::rupiah(100_000), &Place::money(10)).unwrap();
        assert_eq!((adding.unit, adding.now.tiles, adding.added.tiles), (Micros::rupiah(1_000), 202, 100));
        assert_eq!(adding.until(), Some(Day::from_ymd(2027, 1, 3)));
        assert_eq!(adding.labels.first().map(|l| l.text.as_str()), Some("Today"));
        assert_eq!(adding.labels.last().map(|l| l.text.as_str()), Some("Sat 2, Sun 3"));
    }

    /// The picture and the sentence say the same: the front edge of what is there, and the end of what is added, lie in the
    /// day that the forecast names.
    #[test]
    fn the_edges_lie_in_the_days_that_the_words_name() {
        for place in [Place::money(8), Place::phone()] {
            for balance in [202_268, 54_320, 268_860, 30_000, 161_317] {
                let mut account = sample();
                account.balance = Micros::rupiah(balance);
                let edge = |adding: &Adding, tiles: u32| f64::from(tiles) / f64::from(adding.across * adding.along);
                for amount in [50_000, 100_000, 250_000, 500_000, 75_000] {
                    let adding = Adding::lay(&account, Micros::rupiah(amount), &place).unwrap();
                    let tile = edge(&adding, 1);
                    let named = |forecast: Forecast, at: f64| {
                        let Forecast::Until(day) = forecast else { return };
                        let label = adding.labels.iter().find(|l| l.from <= day && day <= l.to).unwrap();
                        assert!(
                            label.start - tile <= at && at <= label.end + tile,
                            "{balance} + {amount}: {label:?}, {at}"
                        );
                    };
                    named(account.forecast(), edge(&adding, adding.now.tiles));
                    named(adding.forecast, edge(&adding, adding.now.tiles + adding.added.tiles));
                }
            }
        }
    }

    #[test]
    fn wrong_amounts() {
        for (amount, error) in
            [(0, AmountError::NotPositive), (-5, AmountError::NotPositive), (1_000_000_001, AmountError::TooLarge)]
        {
            assert_eq!(Adding::lay(&sample(), Micros::rupiah(amount), &Place::phone()), Err(AddError::Amount(error)));
        }
    }

    proptest! {
        #[test]
        fn added_tiles_are_exact(balance in 0i64..=999_999_999, thousands in 20i64..=5_000, phone in any::<bool>()) {
            let mut account = sample();
            account.balance = Micros::rupiah(balance);
            let place = if phone { Place::phone() } else { Place::money(10) };
            let amount = Micros::rupiah(thousands * 1_000);
            let adding = Adding::lay(&account, amount, &place).unwrap();
            prop_assert!(adding.now.tiles + adding.added.tiles <= place.max_tiles);
            let drawn = i64::from(adding.added.tiles) * adding.unit.get();
            let is_less_than_one = adding.added.tiles == 0 && amount < adding.unit;
            prop_assert!((drawn - amount.get()).abs() * 2 <= adding.unit.get() || is_less_than_one);
            prop_assert_eq!(adding.now.start + adding.now.tiles, adding.added.start);
            prop_assert_eq!(adding.bare.tiles + adding.now.tiles + adding.added.tiles, adding.along * adding.across);
        }
    }
}
