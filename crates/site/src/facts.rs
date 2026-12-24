//! The names that the texts in `content/` may use (`content/names.toml`), filled from settings and prices of today.

use std::collections::BTreeSet;

use blance_common::{Ms, Zone, month_name};
use blance_money::{Micros, text};
use blance_store::settings::Settings;
use serde::Serialize;

use crate::offer::{Examples, Listed, examples};

/// One moment of the service, for one kind of visitor. Two visitors with equal facts see equal texts.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Facts {
    pub brand: String,
    pub site: String,
    pub api: String,
    pub support: String,
    pub limits: Limits,
    pub pay: Pay,
    pub keys: Keys,
    pub example_model: String,
    pub example_openai_model: String,
    pub example_embedding_model: String,
    pub operator: Operator,
    /// Customers of an earlier system: nobody was moved yet.
    pub moved_on: String,
    pub sample: Sample,
    /// `Anthropic, Google and OpenAI`, empty when nothing is sold.
    pub makers: String,
    /// The model of the samples as `/v1/models` describes it.
    pub example: ExampleModel,
    /// Whether people can make an account, and pay on the site.
    pub open: Doors,
    pub released: Released,
    /// Whether the Telegram bot answers questions with a model.
    pub bot_chat: bool,
    /// Addresses of pages that are not published yet. No text leads there.
    pub withheld: BTreeSet<&'static str>,
    /// `23 Dec 2026`
    pub date: String,
    #[serde(skip)]
    pub listed: Vec<Listed>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Limits {
    per_minute: String,
    running: String,
    new_per_minute: String,
    new_running: String,
    count_per_minute: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Pay {
    pub packs: String,
    pub min: String,
    pub max: String,
    /// The most in 24 hours.
    pub daily: String,
    pub crypto_min: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Keys {
    default_cap: String,
    max: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Operator {
    pub company: String,
    pub address: String,
    pub registration: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Sample {
    pub model: String,
    pub model_large: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct ExampleModel {
    maker: String,
    context: u64,
    max_output: u64,
}

/// What is open for this visitor today.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub(crate) struct Doors {
    pub sign_up: bool,
    pub pay: bool,
}

/// Programs that somebody can get today.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub(crate) struct Released {
    pub cli: bool,
    pub desktop: bool,
    pub telegram: bool,
}

impl Released {
    pub const fn any(self) -> bool {
        self.cli || self.desktop || self.telegram
    }
}

/// What the facts are made of.
pub(crate) struct From<'a> {
    pub settings: &'a Settings,
    pub site: String,
    pub api: String,
    pub listed: Vec<Listed>,
    pub open: Doors,
    pub released: Released,
    pub bot_chat: bool,
    pub now: Ms,
}

impl Facts {
    pub fn new(from: From<'_>) -> Self {
        let From { settings, site, api, listed, open, released, bot_chat, now } = from;
        let number = |n: u32| text::count(u64::from(n));
        let (limits, pay) = (&settings.limits, &settings.pay);
        let found = examples(&listed);
        let names = names(&found);
        let example = found.claude.map_or_else(
            || ExampleModel { maker: "anthropic".to_owned(), context: 200_000, max_output: 64_000 },
            |m| ExampleModel {
                maker: m.card.maker.to_lowercase(),
                context: m.card.context_tokens,
                max_output: m.card.max_output_tokens,
            },
        );
        Self {
            brand: settings.brand.name.clone(),
            site,
            api,
            support: settings.brand.support_email.clone(),
            limits: Limits {
                per_minute: number(limits.per_minute),
                running: number(limits.running),
                new_per_minute: number(limits.new_per_minute),
                new_running: number(limits.new_running),
                count_per_minute: number(limits.count_per_minute),
            },
            pay: Pay {
                packs: phrase(&pay.packs_idr),
                min: idr(pay.min_idr),
                max: idr(pay.max_idr),
                daily: idr(pay.daily_idr),
                crypto_min: idr(pay.crypto_min_idr.max(pay.min_idr)),
            },
            keys: Keys { default_cap: idr(settings.keys.default_cap_idr), max: number(settings.keys.max) },
            example_model: names[0].clone(),
            example_openai_model: names[1].clone(),
            example_embedding_model: names[2].clone(),
            operator: Operator {
                company: settings.operator.company.clone(),
                address: settings.operator.address.clone(),
                registration: settings.operator.registration.clone(),
            },
            moved_on: String::new(),
            sample: Sample { model: names[3].clone(), model_large: names[4].clone() },
            makers: makers(&listed),
            example,
            open,
            released,
            bot_chat,
            withheld: BTreeSet::new(),
            date: day(now),
            listed,
        }
    }
}

/// The makers of what is sold, in the order of the list; more than four are not all named.
fn makers(listed: &[Listed]) -> String {
    let mut names: Vec<&str> = Vec::new();
    for maker in listed.iter().map(|m| m.card.maker.as_str()).filter(|maker| !maker.is_empty()) {
        if !names.contains(&maker) {
            names.push(maker);
        }
    }
    let more = names.len() > MOST_MAKERS;
    names.truncate(MOST_MAKERS);
    if more {
        names.push("more");
    }
    in_words(&names, "and")
}

const MOST_MAKERS: usize = 4;

/// `a, b and c`
pub(crate) fn in_words(names: &[&str], last: &str) -> String {
    match names.split_last() {
        Some((end, before)) if !before.is_empty() => format!("{} {last} {end}", before.join(", ")),
        Some((only, _)) => (*only).to_owned(),
        None => String::new(),
    }
}

fn names(from: &Examples<'_>) -> [String; 5] {
    let name = |model: Option<&Listed>, other: &str| model.map_or_else(|| other.to_owned(), |m| m.card.id.clone());
    [
        name(from.claude, "YOUR_MODEL"),
        name(from.openai, "YOUR_OPENAI_MODEL"),
        name(from.embedding, "YOUR_EMBEDDING_MODEL"),
        name(from.small, "YOUR_MODEL"),
        name(from.large, "YOUR_MODEL"),
    ]
}

/// `Rp 50.000`
pub(crate) fn idr(rupiah: i64) -> String {
    text::rupiah(Micros::rupiah(rupiah))
}

/// `Rp 50.000, Rp 100.000 or Rp 250.000`
fn phrase(amounts: &[i64]) -> String {
    let words: Vec<String> = amounts.iter().map(|a| idr(*a)).collect();
    in_words(&words.iter().map(String::as_str).collect::<Vec<_>>(), "or")
}

/// The day in Jakarta: `23 Dec 2026`.
pub(crate) fn day(at: Ms) -> String {
    let civil = Zone::jakarta().civil(at);
    let month: String = month_name(civil.month).chars().take(3).collect();
    format!("{} {month} {}", civil.day, civil.year)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_read_as_a_phrase() {
        let plain = |amounts: &[i64]| phrase(amounts).replace('\u{a0}', " ");
        assert_eq!(plain(&[50_000, 100_000, 250_000]), "Rp 50.000, Rp 100.000 or Rp 250.000");
        assert_eq!((plain(&[50_000]), plain(&[])), ("Rp 50.000".to_owned(), String::new()));
    }

    #[test]
    fn four_makers_are_named_and_the_rest_is_more() {
        let listed = |names: &[&str]| {
            makers(&names.iter().map(|n| crate::offer::tests::listed_as(n, n, 1, 1, &[])).collect::<Vec<_>>())
        };
        assert_eq!(listed(&["A", "B", "A"]), "A and B");
        assert_eq!(listed(&["A", "B", "C", "D"]), "A, B, C and D");
        assert_eq!(listed(&["A", "B", "C", "D", "E", "F"]), "A, B, C, D and more");
        assert_eq!((listed(&["A"]), listed(&[])), ("A".to_owned(), String::new()));
    }

    #[test]
    fn a_day_is_that_of_jakarta() {
        assert_eq!(day(Ms::parse("2026-12-22T18:00:00Z").unwrap()), "23 Dec 2026");
    }
}
