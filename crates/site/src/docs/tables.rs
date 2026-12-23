//! What the pages take from this server: prices, errors, changes. Here as Markdown, for `<page>.md`, and as data for HTML.

use std::fmt::Write as _;

use blance_common::Ms;
use blance_money::{Price as Rates, Rates as PerToken, text};
use blance_shapes::Endpoint;
use blance_shapes::codes::{self, Code, Door, Retry};
use blance_store::catalogue::Catalogue;
use blance_store::names::ModelState;
use serde::Serialize;

use crate::facts::{Facts, day};
use crate::offer::Listed;

/// A row of the error table: its anchor is the code (PAR-187).
#[derive(Clone, Debug, Serialize)]
pub(super) struct ErrorRow {
    pub code: &'static str,
    pub http: u16,
    pub says: &'static str,
    pub fix: &'static str,
    /// Whether the same request can work later.
    pub later: bool,
    /// Where it comes from, when that is not every door.
    pub only: &'static str,
    /// It can also end a stream that has begun, and that costs something.
    pub in_stream: bool,
}

/// What the row of such a code says beside "You were not charged".
pub(super) const IN_STREAM: &str = "In a stream that has begun, the input and what was written until then are charged.";

/// Every code that a program can get.
pub(super) fn errors() -> Vec<ErrorRow> {
    let rows = codes::ALL.iter().copied().map(Code::info).filter(|info| info.door != Door::Pages);
    rows.map(|info| ErrorRow {
        code: info.code,
        http: info.http,
        says: info.says,
        fix: info.fix,
        later: info.retry == Retry::Later,
        only: if info.door == Door::Account { "Account API" } else { "" },
        in_stream: [Code::ProviderBusy, Code::ProviderUnreachable, Code::ProviderTimeout]
            .iter()
            .any(|c| c.info().code == info.code),
    })
    .collect()
}

/// A change of the offer on one day.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Change {
    pub at: Ms,
    pub day: String,
    pub model: String,
    pub words: String,
}

/// The newest changes that a page shows.
const MOST_CHANGES: usize = 60;

/// New models, new prices and the days on which models go away, newest first. Only for models on the list.
pub(super) fn changes(catalogue: &Catalogue, listed: &[Listed], now: Ms) -> Vec<Change> {
    let mut out = Vec::new();
    for model in catalogue.models.iter().filter(|m| m.state == ModelState::On) {
        if !listed.iter().any(|l| l.card.id == model.slug) {
            continue;
        }
        let mut change =
            |at: Ms, words: String| out.push(Change { at, day: day(at), model: model.slug.clone(), words });
        let mut last: Option<&Rates> = None;
        for row in &model.prices {
            let words = match last {
                None if row.starts_at <= now => format!("New. {}", price_words(&row.price)),
                None => continue,
                Some(old) if *old == row.price => continue,
                Some(old) if row.starts_at <= now => {
                    format!("New price. {} Before: {}", price_words(&row.price), price_words(old))
                }
                Some(_) => format!("New price from this day on. {}", price_words(&row.price)),
            };
            change(row.starts_at, words);
            last = Some(&row.price);
        }
        if let Some(at) = model.retires_at {
            let words = if at > now {
                "The maker switches this model off on this day."
            } else {
                "The maker has switched this model off."
            };
            change(at, words.to_owned());
        }
    }
    // A price that was there from the beginning has no day.
    out.retain(|change| change.at.get() > 0);
    out.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.model.cmp(&b.model)));
    out.truncate(MOST_CHANGES);
    out
}

pub(super) fn price_words(price: &Rates) -> String {
    match price {
        Rates::Tokens { base, .. } => {
            format!("Input {}, output {} per 1M tokens.", text::rate(base.input), text::rate(base.output))
        }
        Rates::Request { each } => format!("{} per request.", text::price(*each)),
    }
}

/// `/v1/chat/completions`
pub(super) const fn endpoint_path(endpoint: Endpoint) -> &'static str {
    match endpoint {
        Endpoint::Messages => "/v1/messages",
        Endpoint::Chat => "/v1/chat/completions",
        Endpoint::Responses => "/v1/responses",
        Endpoint::Embeddings => "/v1/embeddings",
    }
}

const NO_MODELS: &str = "No models are listed yet.\n";

pub(super) fn models_md(facts: &Facts) -> String {
    if facts.listed.is_empty() {
        return NO_MODELS.to_owned();
    }
    let mut out = "| Model ID | Maker | Context | Longest answer | Endpoints |\n|---|---|--:|--:|---|\n".to_owned();
    for Listed { card, .. } in &facts.listed {
        let paths: Vec<String> = card.endpoints.iter().map(|e| format!("`{}`", endpoint_path(*e))).collect();
        let paused = if card.available { "" } else { ", paused" };
        let until = card.retires_at.map(|at| format!(", until {}", day(at))).unwrap_or_default();
        let longest = if card.max_output_tokens == 0 { "–".to_owned() } else { text::count(card.max_output_tokens) };
        let _ = writeln!(
            out,
            "| `{}`{paused}{until} | {} | {} | {longest} | {} |",
            card.id,
            cell(&card.maker),
            text::count(card.context_tokens),
            paths.join(", ")
        );
    }
    out
}

pub(super) fn prices_md(facts: &Facts) -> String {
    if facts.listed.is_empty() {
        return NO_MODELS.to_owned();
    }
    let mut out = "| Model ID | Input | Output | Cached input | Cache write | Cache write for one hour |\n|---|--:|--:|--:|--:|--:|\n"
        .to_owned();
    let rate = |n: i64| if n == 0 { "–".to_owned() } else { text::rate(n) };
    let row = |r: &PerToken| [r.input, r.output, r.read, r.write_5m, r.write_1h].map(rate).join(" | ");
    for Listed { card, price } in &facts.listed {
        let _ = match price {
            Rates::Request { each } => writeln!(out, "| `{}` | {} per request | | | | |", card.id, text::price(*each)),
            Rates::Tokens { base, long } => {
                let mut wrote = writeln!(out, "| `{}` | {} |", card.id, row(base));
                if let Some(long) = long {
                    let over = text::count(long.over);
                    wrote = writeln!(out, "| `{}` above {over} tokens | {} |", card.id, row(&long.rates));
                }
                wrote
            }
        };
    }
    let _ = write!(out, "\nPrices of {}, in rupiah per one million tokens.\n", facts.date);
    out
}

pub(super) fn errors_md() -> String {
    let mut out = "| Code | Status | What it means | What to do |\n|---|--:|---|---|\n".to_owned();
    for row in errors() {
        let only = if row.only.is_empty() { String::new() } else { format!(" ({})", row.only) };
        let stream = if row.in_stream { format!(" {IN_STREAM}") } else { String::new() };
        let later = if row.later { " Trying again later can work." } else { "" };
        let (says, fix) = (cell(row.says), cell(row.fix));
        let _ = writeln!(out, "| `{}` | {}{only} | {says}{stream} | {fix}{later} |", row.code, row.http);
    }
    out
}

pub(super) fn changes_md(changes: &[Change]) -> String {
    if changes.is_empty() {
        return "There are no changes yet.\n".to_owned();
    }
    changes.iter().map(|c| format!("- {}: `{}`. {}\n", c.day, c.model, c.words)).collect()
}

pub(super) fn estimator_md(facts: &Facts) -> String {
    format!("Use the calculator at {}/docs/models#estimate-your-cost.\n", facts.site)
}

fn cell(text: &str) -> String {
    text.replace('|', "\\|").replace('\n', " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn e35_the_error_table_has_every_code_that_a_program_can_get() {
        let rows = errors();
        let pages = codes::ALL.iter().filter(|c| c.info().door == Door::Pages).count();
        assert_eq!(rows.len() + pages, codes::ALL.len());
        let md = errors_md();
        assert!(rows.iter().all(|r| md.contains(&format!("| `{}` | {}", r.code, r.http))));
        assert!(rows.iter().all(|r| !r.says.is_empty() && !r.fix.is_empty()));
    }
}
