//! The statement and the list of payments (PAR-090 to PAR-092).

use blance_common::{Ms, Zone};
use blance_money::Micros;
use blance_store::names::PayMethod;
use blance_views::{Change, Statement, StatementLine};
use serde::Serialize;

use super::methods::way;

/// What `money.ledger` draws, with the switch between 7 and 30 days.
#[derive(Serialize)]
pub(super) struct Books {
    /// `17 to 23 Dec`
    words: String,
    other: &'static str,
    other_href: &'static str,
    opening_idr_micro: Micros,
    largest: Micros,
    lines: Vec<Line>,
}

#[derive(Serialize)]
struct Line {
    at: Ms,
    what: String,
    href: Option<String>,
    amount_idr_micro: Micros,
    balance_idr_micro: Micros,
    /// Tile and amount of each key that spent something that day.
    parts: Option<Vec<(u32, Micros)>>,
    requests: u64,
}

impl Books {
    pub fn new(statement: Statement, zone: &Zone, is_long: bool) -> Self {
        let last = Ms::new(statement.span.to.get() - 1);
        let (other, other_href) = if is_long {
            ("7 days", "/app/money#statement-head")
        } else {
            ("30 days", "/app/money?days=30#statement-head")
        };
        Self {
            words: span_words(zone, statement.span.from, last.max(statement.span.from)),
            other,
            other_href,
            opening_idr_micro: statement.opening_idr_micro,
            largest: statement.largest_idr_micro,
            lines: statement.lines.into_iter().map(Line::from).collect(),
        }
    }
}

impl From<StatementLine> for Line {
    fn from(line: StatementLine) -> Self {
        let order = line.order_id.map(|id| format!("/app/money/{id}"));
        let (what, href) = match line.what {
            Change::Spent => (String::new(), Some(format!("/app/requests?day={}", line.date))),
            Change::Topup => {
                let name = line.channel.as_deref().map(|channel| way(PayMethod::Bank, Some(channel)).name);
                (name.map_or_else(|| "Payment".to_owned(), |name| format!("{name} payment")), order)
            }
            Change::Code => ("Top-up code redeemed".to_owned(), None),
            Change::Welcome => ("Welcome credit".to_owned(), None),
            Change::Add => ("Credit added".to_owned(), order),
            Change::Take => ("Credit removed".to_owned(), order),
            Change::Reversal => ("Payment taken back".to_owned(), order),
            Change::Import => ("Balance carried over".to_owned(), None),
        };
        let parts = (line.what == Change::Spent)
            .then(|| line.parts.iter().map(|part| (part.tile, part.amount_idr_micro)).collect());
        Self {
            at: line.at,
            what,
            href,
            amount_idr_micro: line.amount_idr_micro,
            balance_idr_micro: line.balance_idr_micro,
            parts,
            requests: line.requests,
        }
    }
}

fn span_words(zone: &Zone, from: Ms, to: Ms) -> String {
    let (from, to) = (zone.civil(from), zone.civil(to));
    let month = |month| blance_common::month_name(month).get(..3).unwrap_or_default();
    let end = format!("{}\u{a0}{}", to.day, month(to.month));
    if (from.day, from.month, from.year) == (to.day, to.month, to.year) {
        end
    } else if (from.month, from.year) == (to.month, to.year) {
        format!("{} to {end}", from.day)
    } else {
        format!("{}\u{a0}{} to {end}", from.day, month(from.month))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_span_names_the_month_once_when_it_is_one() {
        let zone = Zone::jakarta();
        let at = |text: &str| Ms::parse(text).unwrap();
        let words = |from, to| span_words(&zone, at(from), at(to));
        assert_eq!(words("2026-12-17T00:00:00+07:00", "2026-12-23T23:59:59+07:00"), "17 to 23\u{a0}Dec");
        assert_eq!(words("2026-11-28T00:00:00+07:00", "2026-12-23T23:59:59+07:00"), "28\u{a0}Nov to 23\u{a0}Dec");
        assert_eq!(words("2026-12-23T00:00:00+07:00", "2026-12-23T23:59:59+07:00"), "23\u{a0}Dec");
    }
}
