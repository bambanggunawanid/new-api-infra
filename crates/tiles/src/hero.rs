use blance_money::{Micros, text};
use serde::Serialize;

/// A size in CSS pixels.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Space {
    pub width: f64,
    pub height: f64,
}

/// The two page layouts, split at 900 px.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Breakpoint {
    /// Up to 899 px: status, number, forecast and alert come before the floor.
    Phone,
    /// From 900 px.
    Desktop,
}

/// Where the balance stands, and the size of its digits in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "is", content = "px")]
pub enum HeroLayout {
    /// Number, forecast and status stand on the plain gold.
    OnGold(u32),
    /// They stand on the wall above the floor.
    Above(u32),
}

/// Sizes of the balance, largest first.
const SIZES: [u32; 9] = [128, 120, 112, 104, 96, 88, 80, 64, 56];
/// Large numbers are set this much tighter, in parts of the type size.
const TRACKING: f64 = -0.045;
/// Below this size a number on gold no longer leads the page.
const SMALLEST_ON_GOLD: u32 = 80;
/// Air between the number and the edge of the gold, on each side.
const AIR: f64 = 24.0;
/// The forecast needs this width to stay within two lines of 32 px type.
const SENTENCE: f64 = 400.0;
/// Two lines of forecast, one line of status and the gaps between them.
const LINES: f64 = 2.0 * 38.0 + 24.0 + 32.0;

/// Width of an amount as text at 1 px type size, in the bold cut of the page font and as tight as the pages set it.
pub fn number_width(amount: Micros) -> f64 {
    text::rupiah(amount)
        .chars()
        .map(|c| {
            TRACKING
                + match c {
                    '0'..='9' => 0.5667,
                    '.' => 0.25,
                    ' ' | '\u{a0}' => 0.2,
                    'R' => 0.6084,
                    'p' => 0.575,
                    _ => 0.6,
                }
        })
        .sum()
}

/// Decides where the balance stands. `gold` is [`crate::Floor::gold_space`] at the narrowest page this markup is for,
/// so the answer also holds on every wider one; `page` is that page width.
pub fn hero(balance: Micros, gold: Option<Space>, breakpoint: Breakpoint, page: f64) -> HeroLayout {
    let em = number_width(balance);
    let largest =
        |width: f64, height: f64| SIZES.into_iter().find(|&px| f64::from(px) * em <= width && f64::from(px) <= height);
    if breakpoint == Breakpoint::Desktop
        && balance.is_positive()
        && let Some(gold) = gold
        && gold.width >= SENTENCE + 2.0 * AIR
        && let Some(px) = largest(gold.width - 2.0 * AIR, gold.height - LINES - 2.0 * AIR)
        && px >= SMALLEST_ON_GOLD
    {
        return HeroLayout::OnGold(px);
    }
    let margin = if breakpoint == Breakpoint::Phone { 16.0 } else { 48.0 };
    // The narrowest phones get their size from the width itself.
    let fit = SIZES.into_iter().find(|&px| f64::from(px) * em <= page - 2.0 * margin);
    let small = (24..56).rev().find(|&px| f64::from(px) * em <= page - 2.0 * margin);
    HeroLayout::Above(fit.or(small).unwrap_or(24))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::floor::{Account, Floor, Place, Spend, sample};
    use crate::{Day, Slot};

    fn decide(account: &Account, page: f64) -> HeroLayout {
        let floor = Floor::lay(account, &Place::desktop(account));
        hero(account.balance, floor.gold_space(page), Breakpoint::Desktop, page)
    }

    #[test]
    fn the_sample_stands_on_gold() {
        assert_eq!(decide(&sample(), 1_360.0), HeroLayout::OnGold(120));
    }

    #[test]
    fn little_gold_moves_the_number_up() {
        let mut account = sample();
        for (balance, on_gold) in [(0, false), (3_000, false), (30_000, false), (400_000, true), (999_999_999, true)] {
            account.balance = Micros::rupiah(balance);
            account.held = Micros::ZERO;
            let got = decide(&account, 1_280.0);
            assert_eq!(matches!(got, HeroLayout::OnGold(_)), on_gold, "{balance}: {got:?}");
        }
        let phone =
            hero(Micros::rupiah(202_268), Some(Space { width: 360.0, height: 900.0 }), Breakpoint::Phone, 360.0);
        assert_eq!(phone, HeroLayout::Above(64));
        assert_eq!(hero(Micros::rupiah(999_999_999), None, Breakpoint::Phone, 320.0), HeroLayout::Above(45));
    }

    proptest! {
        /// Rp 0 to Rp 999.999.999, one day to 31 days: the number never leaves its place.
        #[test]
        fn the_number_always_fits(balance in 0i64..=999_999_999, daily in 0i64..=50_000_000, days in 1i32..=31, page in 900.0f64..2_560.0) {
            let today = Day(20_810);
            let spend = |ago: i32| Spend { key: 1, slot: Slot(0), day: today.plus(-ago), amount: Micros::rupiah(daily) };
            let account = Account {
                today, from: today.plus(1 - days), spends: (0..days).map(spend).collect(),
                balance: Micros::rupiah(balance), held: Micros::ZERO, pace: Some(Micros::rupiah(daily)),
            };
            let floor = Floor::lay(&account, &Place::desktop(&account));
            let gold = floor.gold_space(page);
            match hero(account.balance, gold, Breakpoint::Desktop, page) {
                HeroLayout::OnGold(px) => {
                    let gold = gold.unwrap();
                    prop_assert!(f64::from(px) * number_width(account.balance) + 2.0 * AIR <= gold.width);
                    prop_assert!(f64::from(px) + LINES + 2.0 * AIR <= gold.height);
                    // Everything on the floor scales with the page, so a wider page never breaks it.
                    let wider = floor.gold_space(page * 1.2).unwrap();
                    prop_assert!(wider.width >= gold.width && wider.height >= gold.height);
                }
                HeroLayout::Above(px) => prop_assert!(f64::from(px) * number_width(account.balance) <= page - 96.0),
            }
        }

        #[test]
        fn phones_always_fit(balance in 0i64..=999_999_999, page in 320.0f64..900.0) {
            let HeroLayout::Above(px) = hero(Micros::rupiah(balance), None, Breakpoint::Phone, page) else { panic!() };
            prop_assert!(f64::from(px) * number_width(Micros::rupiah(balance)) <= page - 32.0);
        }
    }
}
