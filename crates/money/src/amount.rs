use std::iter::Sum;
use std::ops::{Add, AddAssign, Neg, Sub, SubAssign};

use serde::{Deserialize, Serialize};

/// Micro-rupiah in one rupiah.
pub const MICROS_PER_RUPIAH: i64 = 1_000_000;

/// The largest balance, cap or single amount the product accepts: Rp 1.000.000.000.
/// Far below 2^53, so amounts are also exact as JSON numbers in any language.
pub const MAX_AMOUNT: Micros = Micros(1_000_000_000 * MICROS_PER_RUPIAH);

/// An amount of money in millionths of a rupiah.
///
/// `+` and `-` are plain integer operations; release builds keep overflow checks on, so an overflow ends the
/// operation instead of producing a wrong amount.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Micros(i64);

/// Why a number cannot be used as an amount.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AmountError {
    #[error("the amount must be above zero")]
    NotPositive,
    #[error("the amount is larger than Rp 1.000.000.000")]
    TooLarge,
}

impl Micros {
    pub const ZERO: Self = Self(0);

    pub const fn new(micros: i64) -> Self {
        Self(micros)
    }

    /// Whole rupiah as an amount, for numbers this program chose itself and to show what somebody typed. Use
    /// [`Micros::from_rupiah`] for input. What no amount can hold becomes the largest one, which every check refuses.
    pub const fn rupiah(rupiah: i64) -> Self {
        Self(rupiah.saturating_mul(MICROS_PER_RUPIAH))
    }

    /// Whole rupiah typed by a person or sent by a payment provider: must be above zero and within [`MAX_AMOUNT`].
    pub fn from_rupiah(rupiah: i64) -> Result<Self, AmountError> {
        if rupiah <= 0 {
            return Err(AmountError::NotPositive);
        }
        match rupiah.checked_mul(MICROS_PER_RUPIAH).map(Self) {
            Some(amount) if amount <= MAX_AMOUNT => Ok(amount),
            _ => Err(AmountError::TooLarge),
        }
    }

    pub const fn get(self) -> i64 {
        self.0
    }

    /// The whole rupiah in this amount; the rest is cut off (toward zero).
    pub const fn whole_rupiah(self) -> i64 {
        self.0 / MICROS_PER_RUPIAH
    }

    pub const fn is_zero(self) -> bool {
        self.0 == 0
    }

    pub const fn is_positive(self) -> bool {
        self.0 > 0
    }

    pub const fn is_negative(self) -> bool {
        self.0 < 0
    }

    #[must_use]
    pub const fn abs(self) -> Self {
        Self(self.0.saturating_abs())
    }

    /// `self − other`, but never below zero.
    #[must_use]
    pub fn minus_or_zero(self, other: Self) -> Self {
        Self(self.0.saturating_sub(other.0).max(0))
    }

    /// `tokens × rate`. A result beyond the number range becomes the largest number, which no balance can pay.
    pub fn of_tokens(tokens: u64, rate: i64) -> Self {
        let product = i128::from(tokens) * i128::from(rate);
        Self(i64::try_from(product).unwrap_or(i64::MAX))
    }

    #[must_use]
    pub fn saturating_add(self, other: Self) -> Self {
        Self(self.0.saturating_add(other.0))
    }
}

impl Add for Micros {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        Self(self.0 + other.0)
    }
}

impl Sub for Micros {
    type Output = Self;
    fn sub(self, other: Self) -> Self {
        Self(self.0 - other.0)
    }
}

impl AddAssign for Micros {
    fn add_assign(&mut self, other: Self) {
        *self = *self + other;
    }
}

impl SubAssign for Micros {
    fn sub_assign(&mut self, other: Self) {
        *self = *self - other;
    }
}

impl Neg for Micros {
    type Output = Self;
    fn neg(self) -> Self {
        Self(-self.0)
    }
}

impl Sum for Micros {
    fn sum<I: Iterator<Item = Self>>(iter: I) -> Self {
        iter.fold(Self::ZERO, Add::add)
    }
}

#[cfg(feature = "sql")]
mod sql {
    use rusqlite::types::{Assign, FromSql, FromSqlResult, ToSql, ValueRef};

    use super::Micros;

    impl ToSql for Micros {
        fn to_sql(&self, to: Assign<'_>) -> rusqlite::Result<()> {
            to.assign_int(self.0)
        }
    }

    impl FromSql for Micros {
        fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
            value.as_i64().map(Self)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn an_amount_comes_back_as_it_went_in() {
            let db = rusqlite::Connection::open_in_memory().unwrap();
            let amount = Micros::new(-9_007_199_254_740_993);
            let read: Micros = db.query_row("SELECT ?1", (amount,), |r| r.get(0)).unwrap();
            assert_eq!(read, amount);
            assert!(db.query_row("SELECT 1.5", (), |r| r.get::<_, Micros>(0)).is_err());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rupiah_is_a_million_micros() {
        assert_eq!(Micros::rupiah(100_000).get(), 100_000_000_000);
        assert_eq!(Micros::new(1_999_999).whole_rupiah(), 1);
        assert_eq!(Micros::new(-1_999_999).whole_rupiah(), -1);
        // Typed by somebody and shown back to them.
        assert_eq!((Micros::rupiah(i64::MAX).get(), Micros::rupiah(i64::MIN).get()), (i64::MAX, i64::MIN));
        assert_eq!(Micros::new(i64::MIN).abs().get(), i64::MAX);
    }

    #[test]
    fn money_from_outside_must_be_positive_and_within_the_limit() {
        assert_eq!(Micros::from_rupiah(20_000), Ok(Micros::rupiah(20_000)));
        assert_eq!(Micros::from_rupiah(0), Err(AmountError::NotPositive));
        assert_eq!(Micros::from_rupiah(-5), Err(AmountError::NotPositive));
        assert_eq!(Micros::from_rupiah(1_000_000_000), Ok(MAX_AMOUNT));
        assert_eq!(Micros::from_rupiah(1_000_000_001), Err(AmountError::TooLarge));
        assert_eq!(Micros::from_rupiah(i64::MAX), Err(AmountError::TooLarge));
    }

    #[test]
    fn subtracting_more_than_there_is_stops_at_zero() {
        assert_eq!(Micros::rupiah(3).minus_or_zero(Micros::rupiah(5)), Micros::ZERO);
        assert_eq!(Micros::rupiah(5).minus_or_zero(Micros::rupiah(3)), Micros::rupiah(2));
    }

    #[test]
    fn huge_token_counts_never_wrap_into_a_small_price() {
        assert_eq!(Micros::of_tokens(u64::MAX, 1_000_000), Micros::new(i64::MAX));
        assert_eq!(Micros::of_tokens(1_000_000, 48_900), Micros::rupiah(48_900));
    }

    #[test]
    fn json_is_a_plain_whole_number() {
        assert_eq!(serde_json::to_string(&Micros::rupiah(2)).unwrap(), "2000000");
        assert_eq!(serde_json::from_str::<Micros>("2000000").unwrap(), Micros::rupiah(2));
        assert!(serde_json::from_str::<Micros>("2.5").is_err());
        assert!(serde_json::from_str::<Micros>("\"2\"").is_err());
    }
}
