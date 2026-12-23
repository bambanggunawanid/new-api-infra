//! Amounts to buy, in words that mean something: how long they last, or how many answers they pay for.

use blance_common::{Zone, month_name};
use blance_money::Micros;
use blance_money::text::count;
use blance_shapes::{Endpoint, Floor};
use blance_store::{Conn, StoreError};
use serde::Serialize;

use crate::base::{self, Console};

/// Amounts beside each other.
const OFFERS: usize = 3;
/// A usual question with its answer.
const TOKENS: (u64, u64) = (2_500, 1_000);

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(super) struct Offer {
    idr: i64,
    note: String,
}

/// What the numbers of answers were counted with.
#[derive(Clone, Debug, Serialize)]
pub(super) struct Answer {
    model: String,
    tokens_in: u64,
    tokens_out: u64,
    cost_idr_micro: Micros,
}

/// Until when each amount would last at the pace of this account: "to Thu 24 Dec".
pub(super) fn days(floor: &Floor, zone: &Zone, packs: &[i64]) -> Vec<Offer> {
    let balance = floor.free_idr_micro.saturating_add(floor.held_idr_micro);
    let note = |idr: i64| {
        let pace = floor.pace_idr_micro.get();
        if pace <= 0 || floor.too_early {
            return String::new();
        }
        let days = balance.saturating_add(Micros::rupiah(idr)).get() / pace;
        match i32::try_from(days) {
            Ok(days @ 0..=30) => {
                let day = zone.civil(zone.day_start_plus(floor.now, days));
                let month = month_name(day.month).get(..3).unwrap_or_default();
                format!("to {} {}\u{a0}{month}", day.weekday.short(), day.day)
            }
            _ => "more than 30 days".to_owned(),
        }
    };
    packs.iter().take(OFFERS).map(|&idr| Offer { idr, note: note(idr) }).collect()
}

/// How many answers each amount pays for, counted with a model of the middle: neither the cheapest nor the dearest.
pub(super) async fn answers(who: &Console) -> Result<(Option<Answer>, Vec<Offer>), base::Answer> {
    let customer = who.customer().clone();
    let packs: Vec<i64> = who.web().store.settings().pay.packs_idr.iter().copied().take(OFFERS).collect();
    let read = move |c: &Conn| -> Result<_, StoreError> {
        let mut priced = Vec::new();
        for card in blance_views::models(c, &customer, customer.country)? {
            if card.available && card.endpoints.contains(&Endpoint::Chat) {
                let each = blance_views::estimate(c, &card.id, 1, TOKENS.0, TOKENS.1)?.each_idr_micro;
                priced.push((each, card.id));
            }
        }
        priced.sort();
        let middle = priced.len() / 2;
        let Some((cost_idr_micro, model)) = priced.into_iter().nth(middle) else {
            return Ok((None, packs.into_iter().map(|idr| Offer { idr, note: String::new() }).collect()));
        };
        let mut offers = Vec::new();
        for idr in packs {
            let times = blance_views::answers(c, &model, Micros::rupiah(idr), TOKENS.0, TOKENS.1)?;
            offers.push(Offer { idr, note: format!("about {} answers", count(times)) });
        }
        Ok((Some(Answer { model, tokens_in: TOKENS.0, tokens_out: TOKENS.1, cost_idr_micro }), offers))
    };
    Ok(who.web().store.read(read).await?)
}

#[cfg(test)]
mod tests {
    use blance_common::Ms;

    use super::*;

    #[test]
    fn an_amount_says_until_when_it_lasts() {
        let zone = Zone::jakarta();
        let now = Ms::parse("2026-12-23T16:54:30+07:00").unwrap();
        let mut floor = super::super::example::week(&zone, now);
        let notes =
            |floor: &Floor| days(floor, &zone, &[50_000, 1_000_000]).into_iter().map(|o| o.note).collect::<Vec<_>>();
        (floor.free_idr_micro, floor.pace_idr_micro) = (Micros::rupiah(10_000), Micros::rupiah(20_000));
        assert_eq!(notes(&floor), ["to Sat 26\u{a0}Dec", "more than 30 days"]);
        floor.too_early = true;
        assert_eq!(notes(&floor), ["", ""]);
    }
}
