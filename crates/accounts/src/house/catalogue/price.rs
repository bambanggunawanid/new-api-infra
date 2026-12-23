use blance_common::{ModelId, Ms, PriceId};
use blance_money::{LongRates, MAX_AMOUNT, Micros, Price, Rates};
use blance_store::StoreError;
use rusqlite::OptionalExtension as _;
use serde_json::{Map, Value, json};

use super::model::Row;
use crate::Accounts;
use crate::house::operators::{By, Told};
use crate::house::{Field, OpsError};

/// A new price for a model, in rupiah for a million tokens. Prices are never changed: a new row takes over at its time.
#[derive(Clone, Debug, PartialEq)]
pub struct NewPrice {
    pub price: Price,
    /// What the provider charges us for the same.
    pub cost: Option<Price>,
    /// Where the numbers come from: list price in dollars, rate and markup, as [`from_dollars`](super::from_dollars) says it.
    pub source: Value,
    /// `None`: from now on. Running requests keep the price they started with.
    pub starts_at: Option<Ms>,
    pub note: String,
    /// The newest price on the page, so that two people cannot overwrite each other (PAR-158).
    pub seen: Option<PriceId>,
}

/// One number of a price, before and after.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PriceStep {
    /// The name of the column: `input`, `long_write_5m`, `per_request` …
    pub name: &'static str,
    /// Rupiah for a million tokens; for `per_request` micro-rupiah.
    pub before: Option<i64>,
    pub after: Option<i64>,
    /// Ten times more or less than before: probably a typing error (PAR-156). Saving it needs a fresh code.
    pub is_ten_times: bool,
}

/// Columns that a price has, in the order of the page.
fn columns(price: &Price) -> Vec<(&'static str, i64)> {
    match price {
        Price::Request { each } => vec![("per_request", each.get())],
        Price::Tokens { base, long } => {
            let mut all = vec![
                ("input", base.input),
                ("output", base.output),
                ("write_5m", base.write_5m),
                ("write_1h", base.write_1h),
                ("read", base.read),
            ];
            if let Some(LongRates { over, rates }) = long {
                all.extend([
                    ("long_over", i64::try_from(*over).unwrap_or(i64::MAX)),
                    ("long_input", rates.input),
                    ("long_output", rates.output),
                    ("long_write_5m", rates.write_5m),
                    ("long_write_1h", rates.write_1h),
                    ("long_read", rates.read),
                ]);
            }
            all
        }
    }
}

/// Before and after, for the review page. A price for tokens and one for requests have nothing in common.
pub fn compare_prices(before: Option<&Price>, after: &Price) -> Vec<PriceStep> {
    let (before, after) = (before.map(columns).unwrap_or_default(), columns(after));
    let of = |list: &[(&'static str, i64)], name: &str| list.iter().find(|(n, _)| *n == name).map(|(_, value)| *value);
    let mut names: Vec<&'static str> = after.iter().map(|(name, _)| *name).collect();
    names.extend(before.iter().map(|(name, _)| *name).filter(|name| of(&after, name).is_none()));
    let step = |name: &'static str| {
        let (old, new) = (of(&before, name), of(&after, name));
        let far = |a: i64, b: i64| i128::from(a) >= i128::from(b) * 10 && a != b;
        let is_ten_times = name != "long_over" && old.zip(new).is_some_and(|(a, b)| far(a, b) || far(b, a));
        PriceStep { name, before: old, after: new, is_ten_times }
    };
    names.into_iter().map(step).collect()
}

/// Whether customers would pay less than we do for any part of a request.
pub fn is_below_cost(price: &Price, cost: &Price) -> bool {
    let less = |ours: &Rates, theirs: &Rates| {
        ours.input < theirs.input
            || ours.output < theirs.output
            || ours.write_5m < theirs.write_5m
            || ours.write_1h < theirs.write_1h
            || ours.read < theirs.read
    };
    match (price, cost) {
        (Price::Request { each }, Price::Request { each: cost }) => each < cost,
        (Price::Tokens { base, long }, Price::Tokens { base: cost, long: cost_long }) => {
            let long_price = long.map_or(*base, |l| l.rates);
            less(base, cost) || cost_long.is_some_and(|cost| less(&long_price, &cost.rates))
        }
        // Not comparable without knowing the size of a request.
        _ => false,
    }
}

/// The rules of the table `prices`, as sentences. The highest price must be a true worst case, so writing to a cache and
/// long prompts are never cheaper (10-money.md 3.2).
fn check(price: &Price) -> Result<(), Vec<Field>> {
    let mut wrong = Vec::new();
    let mut say = |name: &'static str, says: &str| wrong.push(Field::new(name, says));
    let most = MAX_AMOUNT.whole_rupiah();
    match price {
        Price::Request { each } => {
            if !each.is_positive() || *each > MAX_AMOUNT {
                say("per_request", "Enter a price above zero for each request.");
            }
        }
        Price::Tokens { base, long } => {
            let numbers = columns(price);
            for (name, value) in &numbers {
                if !(0..=most).contains(value) {
                    say(name, "Enter whole rupiah from 0 to 1.000.000.000.");
                }
            }
            if base.input == 0 && base.output == 0 {
                say("input", "A price must be above zero, or the model would be free.");
            }
            if base.write_5m < base.input {
                say("write_5m", "Writing to the cache for 5 minutes cannot cost less than plain input.");
            }
            if base.write_1h < base.write_5m {
                say("write_1h", "Writing to the cache for 1 hour cannot cost less than for 5 minutes.");
            }
            if base.read > base.input {
                say("read", "Reading from the cache cannot cost more than plain input.");
            }
            if let Some(LongRates { over, rates }) = long {
                let is_right = *over > 0
                    && rates.input >= base.input
                    && rates.output >= base.output
                    && rates.write_5m >= base.write_5m.max(rates.input)
                    && rates.write_1h >= base.write_1h.max(rates.write_5m)
                    && (base.read..=rates.input).contains(&rates.read);
                if !is_right {
                    say("long_over", "Prices for long prompts cannot be lower than the usual ones, part by part.");
                }
            }
        }
    }
    if wrong.is_empty() { Ok(()) } else { Err(wrong) }
}

/// `prices.cost` and `routes.cost`: the names of the columns with whole numbers.
pub(super) fn cost_json(cost: Option<&Price>) -> Value {
    let columns: Map<String, Value> = cost
        .map(columns)
        .unwrap_or_default()
        .into_iter()
        .map(|(name, value)| (name.to_owned(), json!(value)))
        .collect();
    columns.into()
}

/// A cost only has to be plausible: providers do have odd prices.
pub(super) fn check_cost(cost: Option<&Price>) -> Result<(), OpsError> {
    let is_right = |cost: &Price| columns(cost).iter().all(|(_, value)| *value >= 0);
    if cost.is_none_or(is_right) {
        return Ok(());
    }
    Err(OpsError::wrong("cost", "What we pay cannot be below zero."))
}

impl Accounts {
    /// Sets a price (PAR-156 to PAR-161). Customers pay it from their next request, or from `starts_at` on.
    pub async fn set_price(&self, by: By, id: ModelId, new: NewPrice) -> Result<PriceId, OpsError> {
        self.act(by, move |tx, acting| {
            acting.owner()?;
            let row = Row::find(tx, id)?;
            check(&new.price).map_err(OpsError::Wrong)?;
            check_cost(new.cost.as_ref())?;
            if !new.source.is_object() || new.source.to_string().len() > 4_096 || new.note.chars().count() > 500 {
                return Err(OpsError::wrong("note", "Use at most 500 characters for the note."));
            }
            let sql = "SELECT max(id) FROM prices WHERE model_id = ?1";
            let newest: Option<PriceId> = tx.prepare_cached(sql)?.query_row([id], |r| r.get(0))?;
            if newest != new.seen {
                return Err(OpsError::Changed);
            }
            let starts_at = new.starts_at.unwrap_or(tx.now());
            if starts_at < tx.now() {
                return Err(OpsError::wrong("starts_at", "A price cannot begin in the past."));
            }
            // The snapshot may be a second old. Then the question "ten times?" looks at the price before that one.
            let catalogue = tx.catalogue();
            let model = catalogue.model_by_id(id);
            let before = model.and_then(|m| m.price_at(starts_at)).map(|p| p.price);
            let steps = compare_prices(before.as_ref(), &new.price);
            if steps.iter().any(|step| step.is_ten_times) {
                acting.stepped()?;
            }
            let price = insert(tx, id, &new, starts_at, &acting.name())?;
            row.touch(tx)?;
            let after = json!({"price": cost_json(Some(&new.price)), "starts_at": starts_at, "id": price.0});
            let told = Told::change(json!({"price": cost_json(before.as_ref())}), after);
            acting.log(tx, "price.set", ("model", &row.slug), told)?;
            Ok(price)
        })
        .await
    }

    /// The newest price row of a model: what [`NewPrice::seen`] must carry.
    pub async fn newest_price(&self, id: ModelId) -> Result<Option<PriceId>, StoreError> {
        self.store()
            .read(move |c| {
                let sql = "SELECT id FROM prices WHERE model_id = ?1 ORDER BY id DESC LIMIT 1";
                Ok(c.prepare_cached(sql)?.query_row([id], |r| r.get(0)).optional()?)
            })
            .await
    }
}

fn insert(tx: &blance_store::Tx, model: ModelId, new: &NewPrice, starts_at: Ms, by: &str) -> Result<PriceId, OpsError> {
    let (unit, base, long, each) = match new.price {
        Price::Request { each } => ("request", Rates::default(), None, each),
        Price::Tokens { base, long } => ("tokens", base, long, Micros::ZERO),
    };
    let over = long.map(|l| i64::try_from(l.over).unwrap_or(i64::MAX));
    let long = long.map(|l| l.rates);
    let id = tx
        .prepare_cached(
            "INSERT INTO prices (model_id, starts_at, unit, input, output, write_5m, write_1h, read, per_request, long_over,
                                 long_input, long_output, long_write_5m, long_write_1h, long_read, cost, source, note,
                                 created_at, created_by)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
        )?
        .insert(rusqlite::params![
            model,
            starts_at,
            unit,
            base.input,
            base.output,
            base.write_5m,
            base.write_1h,
            base.read,
            each,
            over,
            long.map(|l| l.input),
            long.map(|l| l.output),
            long.map(|l| l.write_5m),
            long.map(|l| l.write_1h),
            long.map(|l| l.read),
            cost_json(new.cost.as_ref()).to_string(),
            new.source.to_string(),
            new.note.trim(),
            tx.now(),
            by,
        ])
        .map_err(|error| match StoreError::from(error) {
            error if error.is_duplicate("prices.starts_at") => {
                OpsError::wrong("starts_at", "Another price begins at exactly this time. Choose another one.")
            }
            error => error.into(),
        })?;
    Ok(PriceId(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rates(input: i64, output: i64) -> Rates {
        Rates { input, output, write_5m: input * 5 / 4, write_1h: input * 2, read: input / 10 }
    }

    #[test]
    fn a_price_that_could_give_something_away_is_explained() {
        let good = Price::Tokens { base: rates(1_000, 5_000), long: None };
        assert!(check(&good).is_ok() && check(&Price::Request { each: Micros::rupiah(200) }).is_ok());
        let fields = |price: Price| check(&price).unwrap_err().iter().map(|f| f.name).collect::<Vec<_>>();
        let base = rates(1_000, 5_000);
        assert_eq!(fields(Price::Request { each: Micros::ZERO }), ["per_request"]);
        assert_eq!(fields(Price::Tokens { base: Rates::default(), long: None }), ["input"]);
        assert_eq!(fields(Price::Tokens { base: Rates { write_5m: 999, ..base }, long: None }), ["write_5m"]);
        assert_eq!(fields(Price::Tokens { base: Rates { write_1h: 1_000, ..base }, long: None }), ["write_1h"]);
        assert_eq!(fields(Price::Tokens { base: Rates { read: 1_001, ..base }, long: None }), ["read"]);
        assert_eq!(fields(Price::Tokens { base: Rates { output: -1, ..base }, long: None }), ["output"]);
        let long = |rates| Price::Tokens { base, long: Some(LongRates { over: 200_000, rates }) };
        assert!(check(&long(rates(2_000, 10_000))).is_ok());
        assert_eq!(fields(long(rates(900, 10_000))), ["long_over"]);
    }

    #[test]
    fn par_156_ten_times_off_is_noticed_in_both_directions() {
        let old = Price::Tokens { base: rates(1_000, 5_000), long: None };
        let new = Price::Tokens { base: Rates { input: 10_000, output: 500, ..rates(1_000, 5_000) }, long: None };
        let steps = compare_prices(Some(&old), &new);
        let far: Vec<&str> = steps.iter().filter(|s| s.is_ten_times).map(|s| s.name).collect();
        assert_eq!(far, ["input", "output"]);
        assert_eq!((steps[0].before, steps[0].after), (Some(1_000), Some(10_000)));
        assert!(compare_prices(None, &new).iter().all(|s| !s.is_ten_times && s.before.is_none()));
        assert!(compare_prices(Some(&old), &old).iter().all(|s| !s.is_ten_times));
        // A price that becomes free, or was free, is far off too.
        let free = Price::Tokens { base: Rates { read: 0, ..rates(1_000, 5_000) }, long: None };
        assert!(compare_prices(Some(&old), &free).iter().any(|s| s.name == "read" && s.is_ten_times));
        let each = Price::Request { each: Micros::rupiah(5) };
        assert_eq!(compare_prices(Some(&old), &each).len(), 6, "one new number and five that are gone");
    }

    #[test]
    fn selling_below_cost_is_noticed_for_every_part() {
        let price = Price::Tokens { base: rates(1_000, 5_000), long: None };
        let cost =
            |base, long: Option<Rates>| Price::Tokens { base, long: long.map(|rates| LongRates { over: 1, rates }) };
        assert!(!is_below_cost(&price, &cost(rates(800, 4_000), None)));
        assert!(is_below_cost(&price, &cost(Rates { read: 101, ..rates(800, 4_000) }, None)));
        assert!(is_below_cost(&price, &cost(rates(800, 4_000), Some(rates(1_600, 6_000)))));
        assert!(is_below_cost(&Price::Request { each: Micros::new(1) }, &Price::Request { each: Micros::new(2) }));
    }
}
