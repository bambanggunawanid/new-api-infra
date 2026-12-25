use blance_money::{LongRates, Micros, Price, Rates};
use rusqlite::Row;
use serde::Deserialize;

use crate::names::PriceUnit;

/// A column that holds a count. A negative number there is an error, not a huge count.
pub(crate) fn count(row: &Row<'_>, column: usize) -> rusqlite::Result<u64> {
    let number: i64 = row.get(column)?;
    u64::try_from(number).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(column, number))
}

pub(crate) fn maybe_count(row: &Row<'_>, column: usize) -> rusqlite::Result<Option<u64>> {
    match row.get::<_, Option<i64>>(column)? {
        Some(number) => {
            u64::try_from(number).map(Some).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(column, number))
        }
        None => Ok(None),
    }
}

/// A count on its way into a row. Larger than the column can hold becomes the largest number it can.
pub(crate) fn stored(count: impl TryInto<i64>) -> i64 {
    count.try_into().unwrap_or(i64::MAX)
}

/// The columns of `prices p` that [`price`] reads, in its order.
pub(crate) const PRICE: &str = "p.unit, p.input, p.output, p.write_5m, p.write_1h, p.read, p.per_request, p.long_over, \
     p.long_input, p.long_output, p.long_write_5m, p.long_write_1h, p.long_read";

/// Reads the columns of [`PRICE`], the first of which is `at`.
pub(crate) fn price(row: &Row<'_>, at: usize) -> rusqlite::Result<Price> {
    if row.get::<_, PriceUnit>(at)? == PriceUnit::Request {
        return Ok(Price::Request { each: row.get(at + 6)? });
    }
    let rates = |input, output, write_5m, write_1h, read| -> rusqlite::Result<Rates> {
        Ok(Rates {
            input: row.get(at + input)?,
            output: row.get(at + output)?,
            write_5m: row.get(at + write_5m)?,
            write_1h: row.get(at + write_1h)?,
            read: row.get(at + read)?,
        })
    };
    let long = match maybe_count(row, at + 7)? {
        Some(over) => Some(LongRates { over, rates: rates(8, 9, 10, 11, 12)? }),
        None => None,
    };
    Ok(Price::Tokens { base: rates(1, 2, 3, 4, 5)?, long })
}

/// What a provider charges us: `prices.cost` or `routes.cost`, with the names of the price columns.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Cost {
    input: Option<i64>,
    output: Option<i64>,
    write_5m: Option<i64>,
    write_1h: Option<i64>,
    read: Option<i64>,
    per_request: Option<i64>,
    long_over: Option<u64>,
    long_input: Option<i64>,
    long_output: Option<i64>,
    long_write_5m: Option<i64>,
    long_write_1h: Option<i64>,
    long_read: Option<i64>,
}

/// `None`: nothing is known. A cache price that was left out counts as the next dearer one that is there, so our own cost
/// is never shown too low.
pub(crate) fn cost(json: &str) -> Option<Price> {
    let cost: Cost = serde_json::from_str(json).ok()?;
    if let Some(each) = cost.per_request.filter(|each| *each > 0) {
        return Some(Price::Request { each: Micros::new(each) });
    }
    if cost.input.is_none() && cost.output.is_none() {
        return None;
    }
    let rates = |input: Option<i64>, output: Option<i64>, w5: Option<i64>, w1: Option<i64>, read: Option<i64>| {
        let input = input.unwrap_or(0).max(0);
        let write_5m = w5.unwrap_or(input).max(0);
        Rates {
            input,
            output: output.unwrap_or(0).max(0),
            write_5m,
            write_1h: w1.unwrap_or(write_5m).max(0),
            read: read.unwrap_or(input).max(0),
        }
    };
    let base = rates(cost.input, cost.output, cost.write_5m, cost.write_1h, cost.read);
    let long = cost.long_over.map(|over| LongRates {
        over,
        rates: rates(
            cost.long_input.or(cost.input),
            cost.long_output.or(cost.output),
            cost.long_write_5m,
            cost.long_write_1h,
            cost.long_read,
        ),
    });
    Some(Price::Tokens { base, long })
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;

    #[test]
    fn a_count_is_never_negative() {
        let db = Connection::open_in_memory().unwrap();
        assert_eq!(db.query_row("SELECT 7", (), |r| count(r, 0)).unwrap(), 7);
        assert!(db.query_row("SELECT -7", (), |r| count(r, 0)).is_err());
        assert!(db.query_row("SELECT -7", (), |r| maybe_count(r, 0)).is_err());
        assert_eq!(db.query_row("SELECT NULL", (), |r| maybe_count(r, 0)).unwrap(), None);
        assert_eq!((stored(5), stored(u64::MAX)), (5, i64::MAX));
    }

    #[test]
    fn money_3_5_our_own_cost_has_the_names_of_the_price() {
        assert_eq!(cost("{}"), None);
        assert_eq!(cost("[]"), None);
        assert_eq!(cost(r#"{"per_request": 9}"#), Some(Price::Request { each: Micros::new(9) }));
        let Some(Price::Tokens { base, long }) = cost(r#"{"input": 100, "output": 500, "read": 10}"#) else { panic!() };
        assert_eq!(base, Rates { input: 100, output: 500, write_5m: 100, write_1h: 100, read: 10 });
        assert_eq!(long, None);
        let Some(Price::Tokens { long: Some(long), .. }) =
            cost(r#"{"input": 100, "output": 500, "long_over": 1000, "long_input": 200, "long_write_1h": 400}"#)
        else {
            panic!()
        };
        assert_eq!(long.over, 1_000);
        assert_eq!(long.rates, Rates { input: 200, output: 500, write_5m: 200, write_1h: 400, read: 200 });
        // A number below zero would turn our cost into a gain.
        let Some(Price::Tokens { base, .. }) = cost(r#"{"input": -5, "output": -1}"#) else { panic!() };
        assert_eq!(base, Rates::default());
    }
}
