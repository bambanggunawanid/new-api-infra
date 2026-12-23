//! How numbers are written for people, and how typed amounts are read. Rules: PAR-353, PAR-354.
//!
//! Every function returns ordinary spaces. Pages turn them into no-break spaces with [`no_break`].

use crate::{AmountError, MICROS_PER_RUPIAH, Micros};

const MINUS: &str = "\u{2212}";

/// `Rp 162.500`. Rounded to whole rupiah; a positive amount under one rupiah is `< Rp 1`, never `Rp 0`.
pub fn rupiah(amount: Micros) -> String {
    let sign = if amount.is_negative() { "\u{2212} " } else { "" };
    format!("{sign}{}", unsigned(amount.abs()))
}

/// `+ Rp 250.000` or `− Rp 78.680`, for statements.
pub fn rupiah_signed(amount: Micros) -> String {
    let sign = if amount.is_negative() { MINUS } else { "+" };
    if amount.is_zero() { rupiah(amount) } else { format!("{sign} {}", unsigned(amount.abs())) }
}

/// `Rp 459,95`: two decimals, for the arithmetic on a receipt.
pub fn rupiah_exact(amount: Micros) -> String {
    let sign = if amount.is_negative() { "\u{2212} " } else { "" };
    let micros = amount.abs().get();
    if micros == 0 {
        return "Rp 0".to_owned();
    }
    let sen = round_div(micros, MICROS_PER_RUPIAH / 100);
    if sen == 0 {
        return format!("{sign}< Rp 0,01");
    }
    format!("{sign}Rp {},{:02}", grouped(sen / 100), sen % 100)
}

/// A price: whole rupiah from Rp 100 up, two decimals below.
pub fn price(amount: Micros) -> String {
    let sen = round_div(amount.get().max(0), MICROS_PER_RUPIAH / 100);
    if sen == 0 || sen >= 10_000 { rupiah(amount) } else { rupiah_exact(amount) }
}

/// A token price in rupiah per 1 000 000 tokens.
pub fn rate(rupiah_per_million: i64) -> String {
    format!("Rp {}", grouped(rupiah_per_million))
}

/// `6.214.300`
pub fn count(number: u64) -> String {
    group_digits(&number.to_string())
}

/// `32%`, `< 1%`; never `100%` before it is reached.
pub fn percent(part: Micros, whole: Micros) -> String {
    let (part, whole) = (i128::from(part.get()), i128::from(whole.get()));
    if part <= 0 || whole <= 0 {
        return "0%".to_owned();
    }
    let hundredths = part * 100;
    if hundredths < whole {
        return "< 1%".to_owned();
    }
    let rounded = (hundredths * 2 + whole) / (whole * 2);
    let shown = if part < whole { rounded.min(99) } else { rounded };
    format!("{shown}%")
}

/// `13 s`, `1 min 12 s`, `1 h 2 min`; under half a second `< 1 s`.
pub fn duration(millis: i64) -> String {
    let seconds = round_div(millis.max(0), 1_000);
    match seconds {
        0 => "< 1 s".to_owned(),
        s @ 1..60 => format!("{s} s"),
        s @ 60..3_600 if s % 60 == 0 => format!("{} min", s / 60),
        s @ 60..3_600 => format!("{} min {} s", s / 60, s % 60),
        s if (s % 3_600) / 60 == 0 => format!("{} h", s / 3_600),
        s => format!("{} h {} min", s / 3_600, (s % 3_600) / 60),
    }
}

/// `0,4 s` or `13 s`: one decimal under ten seconds, for the time to the first token.
pub fn seconds(millis: i64) -> String {
    let tenths = round_div(millis.max(0), 100);
    if tenths >= 100 { format!("{} s", round_div(millis, 1_000)) } else { format!("{},{} s", tenths / 10, tenths % 10) }
}

/// Short rupiah for chart axes only: `500`, `15 rb`, `1,2 jt`, `2,5 M`.
pub fn axis(amount: Micros) -> String {
    let rupiah = amount.whole_rupiah();
    let (unit, name) = match rupiah.abs() {
        0..1_000 => return grouped(rupiah),
        1_000..1_000_000 => (1_000, "rb"),
        1_000_000..1_000_000_000 => (1_000_000, "jt"),
        _ => (1_000_000_000, "M"),
    };
    let tenths = round_div(rupiah, unit / 10);
    if tenths % 10 == 0 {
        format!("{} {name}", grouped(tenths / 10))
    } else {
        format!("{},{} {name}", grouped(tenths / 10), (tenths % 10).abs())
    }
}

/// `1 model`, `3 models`, `4.402 requests`.
pub fn plural(number: u64, one: &str, many: &str) -> String {
    format!("{} {}", count(number), if number == 1 { one } else { many })
}

/// Replaces ordinary spaces by no-break spaces, so an amount never wraps.
pub fn no_break(text: &str) -> String {
    text.replace(' ', "\u{a0}")
}

/// Why a typed amount was not understood.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ParseAmountError {
    #[error("no amount was given")]
    Empty,
    #[error("this is not an amount in rupiah")]
    NotAnAmount,
    #[error(transparent)]
    Amount(#[from] AmountError),
}

/// Reads an amount as people type or paste it: `50000`, `50.000`, `Rp 50.000`, `Rp 100.000,00`, `1,500`.
///
/// One or two digits after the last separator are decimals and are dropped; otherwise separators must group the
/// digits in threes. Words such as `50k` are refused, because they are easy to misread.
pub fn parse_rupiah(text: &str) -> Result<Micros, ParseAmountError> {
    let cleaned: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let lower = cleaned.to_ascii_lowercase();
    let digits = lower.strip_prefix("rp.").or_else(|| lower.strip_prefix("rp")).or_else(|| lower.strip_prefix("idr"));
    let digits = digits.unwrap_or(&lower);
    if digits.is_empty() {
        return Err(ParseAmountError::Empty);
    }
    if !digits.chars().all(|c| c.is_ascii_digit() || c == '.' || c == ',') {
        return Err(ParseAmountError::NotAnAmount);
    }
    let whole = match digits.rfind(['.', ',']) {
        Some(at) if (1..=2).contains(&(digits.len() - at - 1)) => &digits[..at],
        _ => digits,
    };
    let mut groups = whole.split(['.', ',']);
    let first = groups.next().unwrap_or_default();
    let mut joined = first.to_owned();
    let mut grouped = false;
    for group in groups {
        if group.len() != 3 {
            return Err(ParseAmountError::NotAnAmount);
        }
        joined.push_str(group);
        grouped = true;
    }
    if first.is_empty() || (grouped && first.len() > 3) {
        return Err(ParseAmountError::NotAnAmount);
    }
    let trimmed = joined.trim_start_matches('0');
    if trimmed.is_empty() {
        return Err(AmountError::NotPositive.into());
    }
    let rupiah: i64 = trimmed.parse().map_err(|_| AmountError::TooLarge)?;
    Ok(Micros::from_rupiah(rupiah)?)
}

fn unsigned(amount: Micros) -> String {
    let micros = amount.get();
    if micros > 0 && micros < MICROS_PER_RUPIAH {
        "< Rp 1".to_owned()
    } else {
        format!("Rp {}", grouped(round_div(micros, MICROS_PER_RUPIAH)))
    }
}

/// Division of a number that is not negative, rounded half up.
fn round_div(number: i64, by: i64) -> i64 {
    let whole = number / by;
    if number % by * 2 >= by { whole + 1 } else { whole }
}

fn grouped(number: i64) -> String {
    let digits = group_digits(&number.unsigned_abs().to_string());
    if number < 0 { format!("{MINUS}{digits}") } else { digits }
}

fn group_digits(digits: &str) -> String {
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push('.');
        }
        out.push(digit);
    }
    out
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn sen(value: i64) -> Micros {
        Micros::new(value * MICROS_PER_RUPIAH / 1_000)
    }

    /// The values the product shows today (golden-format.json). Input in thousandths of a rupiah.
    #[test]
    fn par_353_amounts() {
        for (input, shown) in [
            (0, "Rp 0"),
            (400, "< Rp 1"),
            (500, "< Rp 1"),
            (1_000, "Rp 1"),
            (1_500, "Rp 2"),
            (162_500_400, "Rp 162.500"),
            (162_500_500, "Rp 162.501"),
            (999_999_999_000, "Rp 999.999.999"),
            (-5_000, "\u{2212} Rp 5"),
        ] {
            assert_eq!(rupiah(sen(input)), shown);
        }
        assert_eq!(rupiah_signed(Micros::rupiah(-78_680)), "\u{2212} Rp 78.680");
        assert_eq!(rupiah_signed(Micros::rupiah(250_000)), "+ Rp 250.000");
        assert_eq!(rupiah_signed(Micros::ZERO), "Rp 0");
    }

    #[test]
    fn par_353_receipts_and_prices() {
        assert_eq!(rupiah_exact(sen(459_950)), "Rp 459,95");
        assert_eq!(rupiah_exact(sen(4)), "< Rp 0,01");
        assert_eq!(rupiah_exact(Micros::new(453_303_000)), "Rp 453,30");
        assert_eq!(rupiah_exact(Micros::ZERO), "Rp 0");
        assert_eq!(price(sen(81_500)), "Rp 81,50");
        assert_eq!(price(sen(99_990)), "Rp 99,99");
        assert_eq!(price(sen(99_996)), "Rp 100");
        assert_eq!(price(Micros::rupiah(48_900)), "Rp 48.900");
        assert_eq!(price(Micros::ZERO), "Rp 0");
        assert_eq!(rate(244_500), "Rp 244.500");
    }

    #[test]
    fn par_354_numbers() {
        assert_eq!([0, 999, 1_224, 6_214_300].map(count), ["0", "999", "1.224", "6.214.300"]);
        for (part, shown) in [
            (0, "0%"),
            (4, "< 1%"),
            (321, "32%"),
            (800, "80%"),
            (994, "99%"),
            (998, "99%"),
            (1_000, "100%"),
            (1_300, "130%"),
        ] {
            assert_eq!(percent(Micros::new(part), Micros::new(1_000)), shown);
        }
        assert_eq!(percent(Micros::new(1), Micros::ZERO), "0%");
        for (millis, shown) in [
            (0, "< 1 s"),
            (400, "< 1 s"),
            (600, "1 s"),
            (4_000, "4 s"),
            (60_000, "1 min"),
            (72_000, "1 min 12 s"),
            (3_600_000, "1 h"),
            (3_725_000, "1 h 2 min"),
        ] {
            assert_eq!(duration(millis), shown);
        }
        assert_eq!([410, 9_940, 9_960, 13_000].map(seconds), ["0,4 s", "9,9 s", "10 s", "13 s"]);
        for (amount, shown) in [
            (0, "0"),
            (500, "500"),
            (5_000, "5 rb"),
            (15_000, "15 rb"),
            (1_200_000, "1,2 jt"),
            (2_500_000_000, "2,5 M"),
        ] {
            assert_eq!(axis(Micros::rupiah(amount)), shown);
        }
        assert_eq!(plural(1, "model", "models"), "1 model");
        assert_eq!(plural(4_402, "request", "requests"), "4.402 requests");
    }

    #[test]
    fn par_052_typed_amounts() {
        for (typed, rupiah) in [
            ("Rp 100.000", 100_000),
            ("Rp 100.000,00", 100_000),
            ("rp50.000", 50_000),
            ("Rp. 50.000", 50_000),
            ("IDR 50000", 50_000),
            ("100000.00", 100_000),
            ("1,500", 1_500),
            ("1.5", 1),
            ("12.500.000", 12_500_000),
            ("  50 000 ", 50_000),
            ("1.000.000.000", 1_000_000_000),
        ] {
            assert_eq!(parse_rupiah(typed), Ok(Micros::rupiah(rupiah)), "{typed}");
        }
        assert_eq!(parse_rupiah(""), Err(ParseAmountError::Empty));
        assert_eq!(parse_rupiah("Rp "), Err(ParseAmountError::Empty));
        for wrong in ["abc", "50k", "-5", "1.0000", "1000.000", ".500", "1..000", "٥٠", "1e5", "100.000,000,0x"] {
            assert_eq!(parse_rupiah(wrong), Err(ParseAmountError::NotAnAmount), "{wrong}");
        }
        assert_eq!(parse_rupiah("0"), Err(ParseAmountError::Amount(AmountError::NotPositive)));
        assert_eq!(parse_rupiah("1.000.000.001"), Err(ParseAmountError::Amount(AmountError::TooLarge)));
        assert_eq!(parse_rupiah("99999999999999999999"), Err(ParseAmountError::Amount(AmountError::TooLarge)));
    }

    #[test]
    fn amounts_do_not_wrap_on_a_page() {
        assert_eq!(no_break("Rp 5"), "Rp\u{a0}5");
    }

    proptest! {
        /// What is shown can be typed again and means the same.
        #[test]
        fn shown_amounts_read_back(whole in 1i64..=1_000_000_000) {
            let amount = Micros::rupiah(whole);
            prop_assert_eq!(parse_rupiah(&rupiah(amount)), Ok(amount));
        }

        #[test]
        fn reading_any_text_never_panics(typed in "\\PC{0,40}") {
            let _ = parse_rupiah(&typed);
        }

        #[test]
        fn a_positive_amount_is_never_shown_as_zero(micros in 1i64..5_000_000) {
            prop_assert_ne!(rupiah(Micros::new(micros)), "Rp 0");
            prop_assert_ne!(rupiah_exact(Micros::new(micros)), "Rp 0");
        }
    }
}
