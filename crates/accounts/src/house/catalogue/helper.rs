//! From a provider's price in US dollars to a price in rupiah, once, when the price is saved (10-money.md 3.1, PAR-157).

use blance_money::{LongRates, Price, Rates};
use serde_json::{Value, json};

use crate::house::{Field, OpsError};

/// What the maker's price list says, in dollars for a million tokens, as typed: `3`, `0.30`, `3,75`. An empty text for a
/// cache price means that the list names none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DollarPrice {
    pub input: String,
    pub output: String,
    pub write_5m: String,
    pub write_1h: String,
    pub read: String,
    /// Prices for long prompts: the number of tokens above which they count, input and output.
    pub long: Option<(u64, String, String)>,
}

/// What the helper has worked out. The operator sees it before it is saved.
#[derive(Clone, Debug, PartialEq)]
pub struct Helped {
    /// What customers pay: cost and markup.
    pub price: Price,
    /// What we pay.
    pub cost: Price,
    /// Kept with the price for the margin report.
    pub source: Value,
}

/// Millionths of a dollar. Six places are enough for every price list, and whole numbers never round by surprise.
fn micro_dollars(text: &str) -> Option<i64> {
    let text = text.trim().trim_start_matches('$').replace(',', ".");
    let (whole, part) = text.split_once('.').unwrap_or((&text, ""));
    let is_digits = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
    if whole.len() + part.len() == 0 || whole.len() > 6 || part.len() > 6 || !is_digits(whole) || !is_digits(part) {
        return None;
    }
    let whole: i64 = if whole.is_empty() { 0 } else { whole.parse().ok()? };
    let part: i64 = format!("{part:0<6}").parse().ok()?;
    Some(whole * 1_000_000 + part)
}

/// Whole rupiah, rounded up: a price that was rounded down could be below the cost.
fn rupiah(micro_dollars: i64, rate: i64, markup: u32) -> i64 {
    let exact = i128::from(micro_dollars) * i128::from(rate) * (100 + i128::from(markup));
    let up = (exact + 99_999_999) / 100_000_000;
    i64::try_from(up).unwrap_or(i64::MAX)
}

struct Dollars {
    input: i64,
    output: i64,
    write_5m: i64,
    write_1h: i64,
    read: i64,
}

impl Dollars {
    fn rates(&self, rate: i64, markup: u32) -> Rates {
        let to = |value| rupiah(value, rate, markup);
        Rates {
            input: to(self.input),
            output: to(self.output),
            write_5m: to(self.write_5m),
            write_1h: to(self.write_1h),
            read: to(self.read),
        }
    }

    /// The same shares of the input price for long prompts.
    fn long(&self, input: i64, output: i64) -> Self {
        let share = |part: i64| {
            let scaled = i128::from(part) * i128::from(input) / i128::from(self.input.max(1));
            i64::try_from(scaled).unwrap_or(i64::MAX)
        };
        Self { input, output, write_5m: share(self.write_5m), write_1h: share(self.write_1h), read: share(self.read) }
    }
}

/// Works out the price. `rate` is whole rupiah for a dollar, `markup` percent on top.
///
/// A cache price that the list does not name counts as plain input, so nobody pays too little by accident.
pub fn from_dollars(list: &DollarPrice, rate: i64, markup: u32) -> Result<Helped, OpsError> {
    let mut wrong = Vec::new();
    let mut read = |name: &'static str, text: &str| {
        micro_dollars(text).unwrap_or_else(|| {
            wrong.push(Field::new(name, "Write dollars for a million tokens, such as 3 or 0.30."));
            0
        })
    };
    let (input, output) = (read("input", &list.input), read("output", &list.output));
    let mut or_input = |name, text: &str, other| if text.trim().is_empty() { other } else { read(name, text) };
    let write_5m = or_input("write_5m", &list.write_5m, input);
    let write_1h = or_input("write_1h", &list.write_1h, write_5m);
    let read_price = or_input("read", &list.read, input);
    let long = list.long.as_ref().map(|(over, i, o)| (*over, read("long_input", i), read("long_output", o)));
    if !(1..=1_000_000).contains(&rate) {
        wrong.push(Field::new("rate", "Write how many rupiah a dollar costs."));
    }
    if markup > 1_000 {
        wrong.push(Field::new("markup", "Write the markup in percent, from 0 to 1.000."));
    }
    if !wrong.is_empty() {
        return Err(OpsError::Wrong(wrong));
    }
    let base = Dollars { input, output, write_5m, write_1h, read: read_price };
    let in_rupiah = |markup| Price::Tokens {
        base: base.rates(rate, markup),
        long: long.map(|(over, input, output)| LongRates { over, rates: base.long(input, output).rates(rate, markup) }),
    };
    let source = json!({
        "usd_per_mtok": {
            "input": list.input.trim(), "output": list.output.trim(), "write_5m": list.write_5m.trim(),
            "write_1h": list.write_1h.trim(), "read": list.read.trim(),
            "long": list.long.as_ref().map(|(over, i, o)| json!({"over": over, "input": i.trim(), "output": o.trim()})),
        },
        "rate": rate,
        "markup": markup,
    });
    Ok(Helped { price: in_rupiah(markup), cost: in_rupiah(0), source })
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn list(input: &str, output: &str, write_5m: &str, write_1h: &str, read: &str) -> DollarPrice {
        let own = str::to_owned;
        DollarPrice {
            input: own(input),
            output: own(output),
            write_5m: own(write_5m),
            write_1h: own(write_1h),
            read: own(read),
            long: None,
        }
    }

    #[test]
    fn par_157_dollars_become_rupiah_exactly_and_never_below_the_cost() {
        let helped = from_dollars(&list("5", "25", "6.25", "10", "0.50"), 16_750, 10).unwrap();
        let rates = Rates { input: 92_125, output: 460_625, write_5m: 115_157, write_1h: 184_250, read: 9_213 };
        assert_eq!(helped.price, Price::Tokens { base: rates, long: None });
        let cost = Rates { input: 83_750, output: 418_750, write_5m: 104_688, write_1h: 167_500, read: 8_375 };
        assert_eq!(helped.cost, Price::Tokens { base: cost, long: None });
        assert_eq!((&helped.source["rate"], &helped.source["markup"]), (&json!(16_750), &json!(10)));
        assert_eq!(helped.source["usd_per_mtok"]["read"], "0.50");
    }

    #[test]
    fn a_cache_price_that_is_not_named_counts_as_input_and_long_prompts_keep_the_shares() {
        let mut dollars = list("2", "8", "", "", "");
        dollars.long = Some((200_000, "4".to_owned(), "12".to_owned()));
        let Price::Tokens { base, long: Some(long) } = from_dollars(&dollars, 10_000, 0).unwrap().price else {
            panic!()
        };
        assert_eq!(base, Rates { input: 20_000, output: 80_000, write_5m: 20_000, write_1h: 20_000, read: 20_000 });
        assert_eq!(long.over, 200_000);
        let doubled = Rates { input: 40_000, output: 120_000, write_5m: 40_000, write_1h: 40_000, read: 40_000 };
        assert_eq!(long.rates, doubled);
    }

    #[test]
    fn what_is_not_a_price_is_named() {
        for good in ["3", "0.30", "$3.75", " 3,75 ", ".5", "3."] {
            assert!(micro_dollars(good).is_some(), "{good}");
        }
        for wrong in ["", "$", "-1", "1e3", "1.2.3", "0.1234567", "1234567", "Rp 3"] {
            assert_eq!(micro_dollars(wrong), None, "{wrong}");
        }
        let Err(OpsError::Wrong(fields)) = from_dollars(&list("x", "1", "y", "", ""), 0, 2_000) else { panic!() };
        let names: Vec<&str> = fields.iter().map(|f| f.name).collect();
        assert_eq!(names, ["input", "write_5m", "rate", "markup"]);
    }

    proptest! {
        #[test]
        fn the_price_covers_the_cost_and_keeps_its_order(
            input in 1i64..100_000_000, output in 1i64..500_000_000, rate in 1i64..30_000, markup in 0u32..300,
        ) {
            let text = |micro: i64| format!("{}.{:06}", micro / 1_000_000, micro % 1_000_000);
            let dollars = list(&text(input), &text(output), &text(input * 5 / 4), &text(input * 2), &text(input / 10));
            let helped = from_dollars(&dollars, rate, markup).unwrap();
            prop_assert!(!super::super::is_below_cost(&helped.price, &helped.cost));
            let Price::Tokens { base, .. } = helped.price else { panic!() };
            prop_assert!(base.read <= base.input && base.input <= base.write_5m && base.write_5m <= base.write_1h);
        }
    }
}
