//! What the list of requests says about itself: its headline, its sums, and what stands there when nothing matches.

use blance_common::Ms;
use blance_money::text::{count, plural, rupiah};
use blance_views::{Period, Requests, StateFilter};
use serde::Serialize;

use super::filter::Filter;
use crate::base::Console;

#[derive(Serialize)]
pub(super) struct Totals {
    /// Those in the drawing: everything of the filter that has ended.
    requests: u64,
    pub failed: u64,
    /// "4.405 requests this week."
    words: String,
    /// "3 running, 31 failed."
    more: String,
    /// "8.213.400 tokens in, 512.300 out, Rp 79.878."
    sums: String,
}

#[derive(Default, Serialize)]
pub(super) struct Empty {
    pub words: String,
    pub href: String,
    pub link: &'static str,
}

/// A period in the sentences of the page.
pub(super) struct PeriodWords {
    /// "this week", "on 22 Dec 2026"
    when: String,
    /// "7 days", "22 Dec 2026"
    pub name: String,
}

pub(super) fn period_words(filter: &Filter, who: &Console) -> PeriodWords {
    let zone = &who.customer().zone;
    let says = |when: &str, name: &str| PeriodWords { when: when.to_owned(), name: name.to_owned() };
    match filter.asked.period {
        Period::All => says("in all", "All time"),
        Period::Last(1) => says("today", "Today"),
        Period::Last(7) => says("this week", "7 days"),
        Period::Last(days) => says(&format!("in {days} days"), &format!("{days} days")),
        Period::Between { from, to } => {
            let date = |at: Ms| {
                let civil = zone.civil(at);
                let month = blance_common::month_name(civil.month).get(..3).unwrap_or_default();
                format!("{}\u{a0}{month}\u{a0}{}", civil.day, civil.year)
            };
            let last = Ms::new(to.get().min(who.web().store.now().get()) - 1).max(from);
            let (first, last) = (date(from), date(last));
            if first == last {
                says(&format!("on {first}"), &first)
            } else {
                says(&format!("from {first} to {last}"), &format!("{first} to {last}"))
            }
        }
    }
}

/// The headline counts exactly the requests of the filter, whether they run, have ended or were refused (PAR-064).
pub(super) fn totals(filter: &Filter, list: &Requests, period: &PeriodWords) -> Totals {
    let of = &list.totals;
    let (all, when) = (of.sent(), &period.when);
    let has_cause = filter.asked.cause.is_some();
    let one = |one: &str, many: &str| plural(all, one, many);
    let words = match filter.asked.state {
        _ if all == 0 && filter.is_plain() => "No requests yet.".to_owned(),
        _ if all == 0 => "No request matches.".to_owned(),
        Some(StateFilter::Running) => format!("{} running.", one("request is", "requests are")),
        Some(StateFilter::Ok) => format!("{} finished {when}.", one("request", "requests")),
        Some(StateFilter::Cut) => format!("{} cut off {when}.", one("request was", "requests were")),
        Some(StateFilter::Left) => format!("You disconnected from {} {when}.", one("request", "requests")),
        Some(StateFilter::Stopped) => format!("{} stopped {when}.", one("request was", "requests were")),
        Some(StateFilter::Lost) => format!("{} lost by us {when}.", one("request was", "requests were")),
        Some(StateFilter::Refused) => format!("{} refused {when}.", one("request was", "requests were")),
        Some(StateFilter::Failed) => format!("{} failed {when}.", one("request", "requests")),
        None if has_cause => format!("{} failed {when}.", one("request", "requests")),
        None => format!("{} {when}.", one("request", "requests")),
    };
    let failed = of.brought_nothing();
    let more = match (of.running, failed) {
        _ if filter.asked.state.is_some() || has_cause => String::new(),
        (0, 0) => String::new(),
        (0, failed) => format!("{} failed, at no cost.", count(failed)),
        (running, 0) => format!("{} running.", count(running)),
        (running, failed) => format!("{} running, {} failed.", count(running), count(failed)),
    };
    let usage = &of.usage;
    let sums = if usage.input_tokens + usage.output_tokens == 0 || filter.only_failed() {
        String::new()
    } else {
        let (sent, written) = (count(usage.input_tokens), count(usage.output_tokens));
        format!("{sent} tokens in, {written} out, {}.", rupiah(usage.cost_idr_micro))
    };
    Totals { requests: usage.requests + of.refused, failed, words, more, sums }
}

/// What a list without rows says, and where to look instead (PAR-070).
pub(super) fn empty(filter: &Filter, is_new: bool, period: &PeriodWords) -> Empty {
    let says = |words: String, href: String, link| Empty { words, href, link };
    if is_new {
        let words = "Every request shows here while it runs, with its cost.".to_owned();
        return says(words, "/app/build".to_owned(), "Connect your code");
    }
    if filter.after.is_some() {
        return says("There is nothing older.".to_owned(), filter.with(&[]), "Show the newest");
    }
    let is_narrow = filter.asked.key.is_some() || filter.asked.model.is_some() || filter.asked.cause.is_some();
    if filter.asked.state == Some(StateFilter::Running) {
        let words = "No such request is running now.".to_owned();
        return says(words, filter.with(&[("state", "")]), "Show those that ended");
    }
    if filter.only_failed() && !is_narrow {
        return says(format!("Nothing failed {}.", period.when), filter.with(&[("state", "")]), "Show all requests");
    }
    if filter.asked.period != Period::All {
        let what = if is_narrow || filter.asked.state.is_some() { "No such request" } else { "No request" };
        let href = filter.with(&[("day", ""), ("from", ""), ("to", ""), ("days", "all")]);
        return says(format!("{what} {}.", period.when), href, "Show all time");
    }
    says("No such request.".to_owned(), "/app/requests".to_owned(), "Show every request")
}
