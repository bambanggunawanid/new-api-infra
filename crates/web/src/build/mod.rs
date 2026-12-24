//! Build: connect a program, try a model, see the prices (PAR-095 to PAR-103).

mod connect;
mod prices;
mod samples;
mod talk;

use blance_money::{CacheAsk, Micros, Price};
use blance_shapes::ModelCard;
use blance_store::ledger::worst_case;
use serde::Serialize;

use crate::base::{Answer, Console, Pages};

pub(crate) fn pages() -> Pages {
    Pages::new()
        .get("/app/build", connect::page)
        .post("/app/build/reveal", connect::reveal)
        .get("/app/build/prices", prices::page)
        .get("/app/build/try", talk::page)
        .post("/app/build/try/stream", talk::stream)
}

/// One row of a menu.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct Choice {
    value: String,
    name: String,
}

impl Choice {
    fn new(value: impl Into<String>, name: impl Into<String>) -> Self {
        Self { value: value.into(), name: name.into() }
    }
}

/// A model on sale for this customer, with the price in the form that counts.
#[derive(Clone, Debug)]
struct Sold {
    card: ModelCard,
    price: Price,
}

/// Every model this customer may use now, in the order of the catalogue.
async fn sold(who: &Console) -> Result<Vec<Sold>, Answer> {
    let (customer, country) = (who.customer().clone(), who.network().country);
    let read = who.web().store.read(move |c| {
        let (catalogue, now) = (c.catalogue(), c.now());
        let with_price = |card: ModelCard| {
            let price = catalogue.model(&card.id)?.price_at(now)?.price;
            Some(Sold { card, price })
        };
        let cards = blance_views::models(c, &customer, country)?;
        Ok::<_, blance_store::StoreError>(cards.into_iter().filter_map(with_price).collect())
    });
    Ok(read.await?)
}

/// Rows of a menu of models.
fn menu<'a>(models: impl IntoIterator<Item = &'a Sold>) -> Vec<Choice> {
    models.into_iter().map(|model| Choice::new(&model.card.id, &model.card.id)).collect()
}

/// The most that a request of so many bytes can cost: what is held while it runs, when there is enough credit.
fn held(price: &Price, bytes: u64, limit: u64) -> Micros {
    /// What the relay adds for the framing of the model's maker.
    const FRAMING: u64 = 1_024;
    let ask = worst_case(price, bytes.saturating_add(FRAMING), CacheAsk::None, limit, None);
    ask.input.saturating_add(Micros::of_tokens(limit, ask.output_rate))
}

/// A number as people type it: `2000`, or `2.000`, `2,000` and `2 000` for two thousand. `1,5` is none, and is not read as
/// fifteen.
fn number(typed: &str) -> Result<u64, &'static str> {
    const NONE: &str = "Enter a whole number.";
    let is_mark = |c: char| c.is_whitespace() || matches!(c, '.' | ',' | '\'');
    let groups: Vec<&str> = typed.trim().split(is_mark).collect();
    let is_plain = |group: &&str| !group.is_empty() && group.bytes().all(|b| b.is_ascii_digit());
    let is_grouped = groups.iter().skip(1).all(|group| group.len() == 3) && (groups.len() == 1 || groups[0].len() <= 3);
    if !groups.iter().all(is_plain) || !is_grouped {
        return Err(NONE);
    }
    match groups.concat().parse::<u64>() {
        Ok(number) if number < 1_000_000_000_000 => Ok(number),
        _ => Err("Enter a smaller number."),
    }
}

#[cfg(test)]
mod tests {
    use blance_money::Rates;

    use super::*;

    #[test]
    fn a_number_is_read_with_and_without_its_dots_and_never_becomes_another_one() {
        for (typed, is) in [("2.000", 2_000), (" 1 200 ", 1_200), ("1,000,000", 1_000_000), ("40000", 40_000), ("0", 0)]
        {
            assert_eq!(number(typed), Ok(is), "{typed:?}");
        }
        for typed in ["", "many", "-3", "1,5", "2.5", "1.00", "1000.000", "1e3", "2..000", ".5"] {
            assert_eq!(number(typed), Err("Enter a whole number."), "{typed:?}");
        }
        for typed in ["1000000000000", "99999999999999999999", "999.999.999.999.999.999.999"] {
            assert_eq!(number(typed), Err("Enter a smaller number."), "{typed:?}");
        }
    }

    #[test]
    fn the_most_a_request_can_cost_is_its_whole_input_and_its_longest_answer() {
        let rates = Rates { input: 48_900, output: 244_500, ..Rates::default() };
        let price = Price::Tokens { base: rates, long: None };
        assert_eq!(held(&price, 0, 2_000).whole_rupiah(), 539);
        assert_eq!(held(&Price::Request { each: Micros::rupiah(150) }, 9_000, 2_000), Micros::rupiah(150));
    }
}
