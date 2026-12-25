//! Numbers as payment providers write them: `100000`, `"100000.00"`, `2.69916`. Never through a float.

use serde_json::Value;

/// The digits behind the point that are kept: far more than any provider sends, few enough never to overflow.
const PLACES: u32 = 12;
const ONE: i128 = 10i128.pow(PLACES);

/// A number with up to twelve digits behind the point, and whether that is all of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Decimal(i128, bool);

impl Decimal {
    pub const ZERO: Self = Self(0, true);
    pub const ONE: Self = Self(ONE, true);
    pub const ONE_PERCENT: Self = Self(ONE / 100, true);

    /// Reads a JSON number or a text with one. `None`: not a number, or larger than anything that is real.
    pub fn read(value: &Value) -> Option<Self> {
        match value {
            Value::Number(number) => Self::parse(&number.to_string()),
            Value::String(text) => Self::parse(text),
            _ => None,
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let (text, power) = match text.split_once(['e', 'E']) {
            Some((digits, power)) => (digits, power.parse::<i32>().ok().filter(|p| (-12..=12).contains(p))?),
            None => (text, 0),
        };
        let (minus, text) = match text.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, text.strip_prefix('+').unwrap_or(text)),
        };
        let (whole, part) = text.split_once('.').unwrap_or((text, ""));
        let is_digits = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
        if whole.len() + part.len() == 0 || whole.len() > 18 || part.len() > 30 || !is_digits(whole) || !is_digits(part)
        {
            return None;
        }
        // Zeros at the end say nothing. What does not fit is cut off and remembered: such a number is never a whole one.
        let part = part.trim_end_matches('0');
        let places = i32::try_from(PLACES).ok()? + power - i32::try_from(part.len()).ok()?;
        let digits: i128 = format!("0{whole}{part}").parse().ok()?;
        let scale = 10i128.checked_pow(places.unsigned_abs())?;
        let (value, exact) = match places {
            _ if digits == 0 => (0, true),
            0.. => (digits.checked_mul(scale)?, true),
            _ => (digits / scale, digits % scale == 0),
        };
        Some(Self(if minus { -value } else { value }, exact))
    }

    /// The number when nothing stands behind the point.
    pub fn whole(self) -> Option<i64> {
        if self.1 && self.0 % ONE == 0 { i64::try_from(self.0 / ONE).ok() } else { None }
    }

    pub fn is_positive(self) -> bool {
        self.0 > 0
    }

    pub fn plus(self, other: Self) -> Self {
        Self(self.0.saturating_add(other.0), self.1 && other.1)
    }

    /// `self ÷ other`, rounded down to four places: how much of an invoice arrived. `None` for a division by zero or less.
    pub fn share_of(self, other: Self) -> Option<Self> {
        if other.0 <= 0 || self.0 < 0 {
            return None;
        }
        let ten_thousandths = self.0.checked_mul(10_000)? / other.0;
        Some(Self(ten_thousandths.checked_mul(ONE / 10_000)?, true))
    }

    /// This share of a whole amount, rounded down.
    pub fn of(self, amount: i64) -> Option<i64> {
        i64::try_from(self.0.checked_mul(i128::from(amount))? / ONE).ok()
    }

    /// How far this share is away from the whole.
    pub fn off_by(self) -> Self {
        Self((self.0 - ONE).abs(), self.1)
    }
}

impl std::fmt::Display for Decimal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (whole, part) = (self.0.unsigned_abs() / ONE.unsigned_abs(), self.0.unsigned_abs() % ONE.unsigned_abs());
        if self.0 < 0 {
            f.write_str("-")?;
        }
        write!(f, "{whole}")?;
        if part > 0 {
            write!(f, ".{}", format!("{part:012}").trim_end_matches('0'))?;
        }
        Ok(())
    }
}

/// A whole rupiah amount: `100000`, `"100000"`, `"100000.00"`. `100000.01` is no such amount and matches nothing.
pub(crate) fn whole(value: &Value) -> Option<i64> {
    Decimal::read(value)?.whole()
}

/// A text field; a number is read as its digits, because providers change between the two.
pub(crate) fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.trim().to_owned(),
        Value::Number(number) => number.to_string(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use serde_json::json;

    use super::*;

    #[test]
    fn whole_rupiah_amounts_read_as_in_the_golden_file() {
        for (value, amount) in [
            (json!(100_000), Some(100_000)),
            (json!("100000"), Some(100_000)),
            (json!("100000.00"), Some(100_000)),
            (json!(100_000.0), Some(100_000)),
            (json!("100000.01"), None),
            (json!("100000.0000000000000001"), None),
            (json!("1e5"), Some(100_000)),
            (json!(" 5 "), Some(5)),
            (json!(true), None),
            (Value::Null, None),
            (json!("abc"), None),
            (json!("NaN"), None),
            (json!(""), None),
            (json!("."), None),
            (json!("-5"), Some(-5)),
            (json!("99999999999999999999"), None),
            (json!("1e99"), None),
            (json!("1 000"), None),
            (json!([1]), None),
        ] {
            assert_eq!(whole(&value), amount, "{value}");
        }
    }

    #[test]
    fn the_share_of_an_invoice_that_arrived_as_in_the_golden_file() {
        let share = |value: &str, sent: &str| {
            Decimal::parse(sent).unwrap().share_of(Decimal::parse(value).unwrap()).map(|s| s.to_string())
        };
        assert_eq!(share("6.13", "6.13").as_deref(), Some("1"));
        assert_eq!(share("6.13", "6.07").as_deref(), Some("0.9902"));
        assert_eq!(share("6.13", "5.5").as_deref(), Some("0.8972"));
        assert_eq!(
            share("2.7135533485292523", "2.7135533485292523").as_deref(),
            Some("1"),
            "as exact as a float prints"
        );
        assert_eq!(share("0", "1"), None);
        assert_eq!(share("2", "-1"), None);
        assert_eq!(Decimal::parse("0.95").unwrap().of(60_000), Some(57_000));
        assert_eq!(Decimal::parse("0.99").unwrap().off_by(), Decimal::parse("0.01").unwrap());
        assert_eq!(Decimal::parse("-2.5000").unwrap().to_string(), "-2.5");
        assert_eq!(text(&json!(151_811_887)), "151811887");
    }

    proptest! {
        #[test]
        fn any_text_can_be_read_and_what_is_read_prints_the_same_number(text in "[-+0-9.eE ]{0,24}") {
            if let Some(number) = Decimal::parse(&text) {
                prop_assert_eq!(Decimal::parse(&number.to_string()).map(|n| n.0), Some(number.0), "{}", text);
            }
        }

        #[test]
        fn whole_numbers_survive(number in -1_000_000_000_000i64..1_000_000_000_000) {
            prop_assert_eq!(whole(&json!(number)), Some(number));
            prop_assert_eq!(whole(&json!(format!("{number}.000"))), Some(number));
            prop_assert_eq!(whole(&json!(format!("{number}.001"))), None);
        }
    }
}
