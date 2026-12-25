//! What the address of the list asks for, and the addresses that lead from one list to another.

use blance_common::{Id, Key, Req, Zone};
use blance_views::{Cursor, Period, RequestFilter, StateFilter};
use serde::Deserialize;

/// The query as it came. Unknown words are left out, so an old address still shows a list.
#[derive(Clone, Default, Deserialize)]
#[serde(default)]
pub(super) struct Asked {
    pub days: String,
    pub day: String,
    pub from: String,
    pub to: String,
    pub key: String,
    pub model: String,
    pub state: String,
    pub cause: String,
    /// A model or the id of a request.
    pub q: String,
    pub cursor: String,
    /// The request that is open beside the list.
    pub open: String,
}

/// The query, understood.
#[derive(Clone, Debug)]
pub(super) struct Filter {
    pub asked: RequestFilter,
    pub after: Option<Cursor>,
    pub open: Option<Id<Req>>,
    /// The word for the period in the address: `7`, `30`, `all`; empty for a day or a span.
    pub days: &'static str,
    /// The parts of the address that say which requests: name and value.
    parts: Vec<(&'static str, String)>,
}

/// Periods of the menu.
pub(super) const DAYS: [(&str, &str); 4] = [("1", "Today"), ("7", "7 days"), ("30", "30 days"), ("all", "All time")];

/// Ways to end, for the menu, with the words of the lists.
pub(super) const STATES: [(StateFilter, &str); 8] = [
    (StateFilter::Failed, "Failed"),
    (StateFilter::Ok, "Finished"),
    (StateFilter::Running, "Running"),
    (StateFilter::Cut, "Cut off"),
    (StateFilter::Left, "You disconnected"),
    (StateFilter::Stopped, "Stopped"),
    (StateFilter::Refused, "Refused"),
    (StateFilter::Lost, "Lost by us"),
];

impl Filter {
    pub fn read(asked: &Asked, zone: &Zone) -> Self {
        let some = |text: &String| Some(text.trim().to_owned()).filter(|text| !text.is_empty() && text.len() <= 100);
        // The menu of periods was used while a day was chosen.
        let asked = &if asked.days.is_empty() {
            asked.clone()
        } else {
            Asked { day: String::new(), from: String::new(), to: String::new(), ..asked.clone() }
        };
        let period = Period::read(
            zone,
            some(&asked.days).as_deref(),
            some(&asked.day).as_deref(),
            some(&asked.from).as_deref(),
            some(&asked.to).as_deref(),
        );
        let is_span = period.is_some() && [&asked.day, &asked.from, &asked.to].iter().any(|text| !text.is_empty());
        let days = match (&period, is_span) {
            (Some(_), true) => "",
            (Some(_), false) => DAYS.iter().find(|days| days.0 == asked.days).map_or("7", |days| days.0),
            _ => "7",
        };
        // A period that is not in the menu counts as the usual one.
        let period = if is_span || days == asked.days { period.unwrap_or(Period::WEEK) } else { Period::WEEK };
        let key: Option<Id<Key>> = asked.key.parse().ok();
        let (state, model, cause) = (StateFilter::parse(&asked.state), some(&asked.model), some(&asked.cause));
        let mut parts = Vec::new();
        if is_span {
            parts.extend([("day", asked.day.clone()), ("from", asked.from.clone()), ("to", asked.to.clone())]);
        } else if days != "7" {
            parts.push(("days", days.to_owned()));
        }
        parts.extend([
            ("key", key.map(|key| key.to_string()).unwrap_or_default()),
            ("model", model.clone().unwrap_or_default()),
            ("state", state.map(|state| state.as_str().to_owned()).unwrap_or_default()),
            ("cause", cause.clone().unwrap_or_default()),
        ]);
        parts.retain(|(_, value)| !value.is_empty());
        Self {
            asked: RequestFilter { period, key, model, state, cause, ended: true },
            after: Cursor::parse(&asked.cursor),
            open: asked.open.parse().ok(),
            days,
            parts,
        }
    }

    /// The address of this list with some parts changed; an empty value takes one away. Page and open request begin again.
    pub fn with(&self, changes: &[(&'static str, &str)]) -> String {
        let mut parts = self.parts.clone();
        for (name, value) in changes {
            parts.retain(|(known, _)| known != name);
            if !value.is_empty() {
                parts.push((name, (*value).to_owned()));
            }
        }
        let query = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(parts).finish();
        if query.is_empty() { "/app/requests".to_owned() } else { format!("/app/requests?{query}") }
    }

    /// One part of the address.
    pub fn part(&self, name: &str) -> Option<&str> {
        self.parts.iter().find(|part| part.0 == name).map(|part| part.1.as_str())
    }

    /// The list is about today because the menu says so, not because a day was opened.
    pub fn asked_for_today_only(&self) -> bool {
        self.days == "1"
    }

    /// The address of this very page of the list, with a request opened beside it or none.
    pub fn here(&self, open: Option<Id<Req>>) -> String {
        let mut address = self.with(&[]);
        let after = self.after.as_ref().map(|cursor| ("cursor", cursor.to_string()));
        for (name, value) in after.into_iter().chain(open.map(|id| ("open", id.to_string()))) {
            let sign = if address.contains('?') { '&' } else { '?' };
            address.push_str(&format!("{sign}{name}={value}"));
        }
        address
    }

    /// Whether this is the list as it comes without any choice, from its beginning.
    pub fn is_plain(&self) -> bool {
        self.parts.is_empty() && self.after.is_none()
    }

    /// Whether the list is about requests in every state.
    pub fn is_of_all(&self) -> bool {
        self.asked.state.is_none() && self.asked.cause.is_none()
    }

    /// Whether the list is only about failures.
    pub fn only_failed(&self) -> bool {
        matches!(self.asked.state, Some(StateFilter::Failed | StateFilter::Refused)) || self.asked.cause.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(change: impl FnOnce(&mut Asked)) -> Filter {
        let mut asked = Asked::default();
        change(&mut asked);
        Filter::read(&asked, &Zone::jakarta())
    }

    #[test]
    fn an_address_without_a_choice_is_the_last_week() {
        let filter = read(|_| {});
        assert!(filter.is_plain());
        assert_eq!((filter.asked.period, filter.days), (Period::WEEK, "7"));
        assert_eq!(filter.with(&[]), "/app/requests");
    }

    #[test]
    fn words_that_nobody_knows_are_left_out() {
        let filter = read(|a| (a.days, a.state, a.key) = ("9".into(), "burnt".into(), "nobody".into()));
        assert!(filter.is_plain(), "{filter:?}");
    }

    #[test]
    fn every_filter_stands_in_the_address_and_can_be_taken_away() {
        let filter = read(|a| {
            (a.day, a.state, a.model) = ("2026-12-22".into(), "failed".into(), "gpt-5-mini".into());
            a.cause = "provider_timeout".into();
        });
        assert_eq!(filter.days, "");
        assert!(filter.only_failed());
        assert_eq!(filter.with(&[("cause", "")]), "/app/requests?day=2026-12-22&model=gpt-5-mini&state=failed");
        assert_eq!(
            filter.with(&[("day", ""), ("cause", ""), ("state", ""), ("days", "30")]),
            "/app/requests?model=gpt-5-mini&days=30"
        );
    }
}
