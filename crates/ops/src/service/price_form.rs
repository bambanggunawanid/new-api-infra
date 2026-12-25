//! The fields of a price, in dollars, in rupiah or for each request, and how they are read (PAR-156 to PAR-161).

use blance_accounts::catalogue::{DollarPrice, from_dollars};
use blance_accounts::{Field, OpsError};
use blance_common::Ms;
use blance_money::{LongRates, Price, Rates, text};
use blance_relay::presets;
use blance_store::catalogue::Model;
use serde_json::{Value, json};

use crate::act::{Input, Sheet, amount, number};
use crate::fields::{Fields, moment};
use crate::words;

/// Parts that most prices do without stand behind this word.
const CACHE: &str = "Cache prices";
const LONG: &str = "Long prompts";

/// How the numbers are typed.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Way {
    /// Dollars from the maker's list, with rate and markup.
    Dollars,
    Rupiah,
    /// One price for each request.
    Request,
}

impl Way {
    pub fn read(text: &str) -> Self {
        match text {
            "rupiah" => Self::Rupiah,
            "request" => Self::Request,
            _ => Self::Dollars,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dollars => "dollars",
            Self::Rupiah => "rupiah",
            Self::Request => "request",
        }
    }
}

/// What the form says: price, cost, and where the numbers come from.
pub(super) struct Typed {
    pub price: Price,
    pub cost: Option<Price>,
    pub source: Value,
    pub starts_at: Option<Ms>,
}

pub(super) fn dollar_fields(sheet: Sheet, m: &Model, rate: Option<i64>, markup: u32) -> Sheet {
    // The list prices of the preset are a proposal. They were read on a certain day, so the page says which.
    let preset = presets::models().iter().find(|p| p.slug == m.slug);
    let usd =
        |pick: fn(&presets::UsdPrice) -> presets::Usd| preset.map(|p| pick(&p.usd).to_string()).unwrap_or_default();
    let long = preset.and_then(|p| p.usd_long.as_ref());
    let sheet = sheet
        .ask(Input::text("usd_input", "Tokens in, $ for 1M").value(usd(|p| p.input)).short())
        .ask(Input::text("usd_output", "Tokens out, $ for 1M").value(usd(|p| p.output)).short())
        .ask(Input::text("usd_write_5m", "Written to cache, $ for 1M").value(usd(|p| p.write_5m)).short().optional().fold(CACHE))
        .ask(Input::text("usd_write_1h", "Written to cache for 1\u{a0}h, $ for 1M").value(usd(|p| p.write_1h)).short().optional().fold(CACHE))
        .ask(Input::text("usd_read", "Read from cache, $ for 1M").value(usd(|p| p.read)).short().optional().fold(CACHE))
        .ask(Input::number("long_over", "Long prompts begin above").value(long.map(|l| text::count(l.over)).unwrap_or_default()).optional().hint("Tokens in. Empty: one price for every length.").fold(LONG))
        .ask(Input::text("usd_long_input", "Long: tokens in, $ for 1M").value(long.map(|l| l.input.to_string()).unwrap_or_default()).short().optional().fold(LONG))
        .ask(Input::text("usd_long_output", "Long: tokens out, $ for 1M").value(long.map(|l| l.output.to_string()).unwrap_or_default()).short().optional().fold(LONG))
        .ask(Input::number("rate", "Rupiah for one dollar").value(rate.map(|rate| text::count(rate.unsigned_abs())).unwrap_or_default()))
        .ask(Input::number("markup", "Your markup, percent").value(markup.to_string()))
        .says("Cost and markup are worked out once, now. A dollar that moves later changes nothing until you set a new price.")
        .says("A cache price that the list does not name counts as plain input.");
    match preset {
        Some(p) => sheet.says(format!(
            "The dollar prices were read on {}. Compare them with the maker’s page.",
            words::day(&p.read_on)
        )),
        None => sheet,
    }
}

pub(super) fn rupiah_fields(sheet: Sheet, now: Option<&Price>, cost: Option<&Price>) -> Sheet {
    let of = |price: Option<&Price>| match price {
        Some(Price::Tokens { base, long }) => (Some(*base), *long),
        _ => (None, None),
    };
    let ((base, long), (cost, _)) = (of(now), of(cost));
    let least = |cost: Option<i64>| {
        cost.map(|cost| format!("From Rp\u{a0}{} on it covers the cost.", text::count(cost.unsigned_abs())))
            .unwrap_or_default()
    };
    let shown = |value: Option<i64>| value.map(|v| text::count(v.unsigned_abs())).unwrap_or_default();
    let field = |name: &'static str, label: &str, value: Option<i64>| Input::number(name, label).value(shown(value));
    sheet
        .ask(field("input", "Tokens in, Rp for 1M", base.map(|b| b.input)).hint(least(cost.map(|c| c.input))))
        .ask(field("output", "Tokens out, Rp for 1M", base.map(|b| b.output)).hint(least(cost.map(|c| c.output))))
        .ask(field("write_5m", "Written to cache, Rp for 1M", base.filter(|b| b.write_5m != b.input).map(|b| b.write_5m)).optional().fold(CACHE))
        .ask(field("write_1h", "Written to cache for 1\u{a0}h, Rp for 1M", base.filter(|b| b.write_1h != b.write_5m).map(|b| b.write_1h)).optional().fold(CACHE))
        .ask(field("read", "Read from cache, Rp for 1M", base.filter(|b| b.read != b.input).map(|b| b.read)).optional().fold(CACHE))
        .ask(Input::number("long_over", "Long prompts begin above").value(long.map(|l| text::count(l.over)).unwrap_or_default()).optional().hint("Tokens in. Empty: one price for every length.").fold(LONG))
        .ask(field("long_input", "Long: tokens in, Rp for 1M", long.map(|l| l.rates.input)).optional().fold(LONG))
        .ask(field("long_output", "Long: tokens out, Rp for 1M", long.map(|l| l.rates.output)).optional().fold(LONG))
        .ask(field("cost_input", "Costs you: tokens in, Rp for 1M", cost.map(|c| c.input)).optional())
        .ask(field("cost_output", "Costs you: tokens out, Rp for 1M", cost.map(|c| c.output)).optional())
        .says("A cache price that stays empty counts as plain input.")
        .says("Cache and long prices of your cost follow the same shares as those of the price. Without a cost the margin cannot be shown.")
}

/// The same share of the input price as in `rates`.
fn scale(part: i64, input: i64, from: i64) -> i64 {
    let scaled = i128::from(part) * i128::from(input) / i128::from(from.max(1));
    i64::try_from(scaled).unwrap_or(i64::MAX)
}

fn follow(rates: &Rates, input: i64, output: i64) -> Rates {
    Rates {
        input,
        output,
        write_5m: scale(rates.write_5m, input, rates.input),
        write_1h: scale(rates.write_1h, input, rates.input),
        read: scale(rates.read, input, rates.input),
    }
}

fn read_dollars(form: &Fields, wrong: &mut Vec<Field>) -> Option<(Price, Option<Price>, Value)> {
    let get = |name: &str| form.get(name).to_owned();
    let over = number::<u64>(form, "long_over", wrong);
    let list = DollarPrice {
        input: get("usd_input"),
        output: get("usd_output"),
        write_5m: get("usd_write_5m"),
        write_1h: get("usd_write_1h"),
        read: get("usd_read"),
        long: over.map(|over| (over, get("usd_long_input"), get("usd_long_output"))),
    };
    let (rate, markup) = (number(form, "rate", wrong).unwrap_or(0), number(form, "markup", wrong).unwrap_or(0));
    match from_dollars(&list, rate, markup) {
        Ok(helped) => Some((helped.price, Some(helped.cost), helped.source)),
        Err(OpsError::Wrong(fields)) => {
            // The helper names the parts of the price, the form has a field for each in dollars.
            wrong.extend(fields.into_iter().map(|field| Field { name: dollar_name(field.name), ..field }));
            None
        }
        Err(error) => {
            wrong.push(Field::new("rate", error.to_string()));
            None
        }
    }
}

fn dollar_name(name: &'static str) -> &'static str {
    match name {
        "input" => "usd_input",
        "output" => "usd_output",
        "write_5m" => "usd_write_5m",
        "write_1h" => "usd_write_1h",
        "read" => "usd_read",
        "long_input" => "usd_long_input",
        "long_output" => "usd_long_output",
        other => other,
    }
}

fn read_rupiah(form: &Fields, wrong: &mut Vec<Field>) -> (Price, Option<Price>, Value) {
    let input = number(form, "input", wrong).unwrap_or(0);
    let output = number(form, "output", wrong).unwrap_or(0);
    let write_5m = number(form, "write_5m", wrong).unwrap_or(input);
    let base = Rates {
        input,
        output,
        write_5m,
        write_1h: number(form, "write_1h", wrong).unwrap_or(write_5m),
        read: number(form, "read", wrong).unwrap_or(input),
    };
    let long = number::<u64>(form, "long_over", wrong).map(|over| {
        let input = number(form, "long_input", wrong).unwrap_or(base.input);
        let output = number(form, "long_output", wrong).unwrap_or(base.output);
        LongRates { over, rates: follow(&base, input, output) }
    });
    let cost = (number(form, "cost_input", wrong), number(form, "cost_output", wrong));
    let cost = match cost {
        (Some(input), Some(output)) => Some(Price::Tokens {
            base: follow(&base, input, output),
            long: long.map(|l| {
                let rates = follow(
                    &l.rates,
                    scale(input, l.rates.input, base.input),
                    scale(output, l.rates.output, base.output),
                );
                LongRates { over: l.over, rates }
            }),
        }),
        (None, None) => None,
        _ => {
            wrong.push(Field::new("cost_input", "Write both costs, or neither."));
            None
        }
    };
    (Price::Tokens { base, long }, cost, json!({"typed": "rupiah"}))
}

fn read_request(form: &Fields, wrong: &mut Vec<Field>) -> (Price, Option<Price>, Value) {
    let each = amount(form, "per_request", wrong);
    let cost = form.some("cost_request").map(|_| Price::Request { each: amount(form, "cost_request", wrong) });
    (Price::Request { each }, cost, json!({"typed": "rupiah"}))
}

pub(super) fn read(form: &Fields, way: Way, now: Ms, wrong: &mut Vec<Field>) -> Option<Typed> {
    let starts_at = moment(form.get("starts_at")).unwrap_or_else(|()| {
        wrong.push(Field::new("starts_at", "Choose a day and a time, or leave it empty."));
        None
    });
    if starts_at.is_some_and(|at| at < now) {
        wrong.push(Field::new("starts_at", "A price cannot begin in the past."));
    }
    let (price, cost, source) = match way {
        Way::Dollars => read_dollars(form, wrong)?,
        Way::Rupiah => read_rupiah(form, wrong),
        Way::Request => read_request(form, wrong),
    };
    Some(Typed { price, cost, source, starts_at })
}

#[cfg(test)]
mod tests {
    use blance_accounts::catalogue::is_below_cost;

    use super::*;

    #[test]
    fn empty_cache_prices_count_as_plain_input() {
        let mut wrong = Vec::new();
        let form = Fields::of(&[("input", "50.000"), ("output", "250.000")]);
        let (price, cost, _) = read_rupiah(&form, &mut wrong);
        let base = Rates { input: 50_000, output: 250_000, write_5m: 50_000, write_1h: 50_000, read: 50_000 };
        assert_eq!(price, Price::Tokens { base, long: None });
        assert!(cost.is_none() && wrong.is_empty());
    }

    #[test]
    fn cost_follows_the_shares_of_the_price() {
        let mut wrong = Vec::new();
        let form = Fields::of(&[
            ("input", "60000"),
            ("output", "300000"),
            ("write_5m", "75000"),
            ("write_1h", "120000"),
            ("read", "6000"),
            ("long_over", "200000"),
            ("long_input", "120000"),
            ("long_output", "450000"),
            ("cost_input", "50000"),
            ("cost_output", "250000"),
        ]);
        let (price, cost, _) = read_rupiah(&form, &mut wrong);
        let Some(Price::Tokens { base, long: Some(long) }) = cost else { panic!("{cost:?}") };
        assert_eq!((base.write_5m, base.write_1h, base.read), (62_500, 100_000, 5_000));
        assert_eq!((long.rates.input, long.rates.output, long.rates.read), (100_000, 375_000, 10_000));
        assert!(!is_below_cost(&price, &cost.unwrap()));
    }

    #[test]
    fn half_a_cost_and_wrong_dollars_are_named_at_their_field() {
        let mut wrong = Vec::new();
        read_rupiah(&Fields::of(&[("input", "1"), ("output", "1"), ("cost_input", "1")]), &mut wrong);
        assert_eq!(wrong[0].name, "cost_input");
        let mut wrong = Vec::new();
        let form = Fields::of(&[("usd_input", "three"), ("usd_output", "15"), ("rate", "16.300"), ("markup", "0")]);
        assert!(read_dollars(&form, &mut wrong).is_none());
        assert_eq!(wrong.iter().map(|f| f.name).collect::<Vec<_>>(), ["usd_input"]);
    }
}
