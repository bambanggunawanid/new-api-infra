//! The list of keys: what needs somebody first, every cap on one scale.

use blance_common::{Id, Key, Ms, Zone};
use blance_money::Micros;
use blance_money::text::count;
use blance_shapes::KeyState;
use blance_ui::Section;
use blance_views::{KeyCounts, KeyFilter, Keys};
use serde::{Deserialize, Serialize};

use super::{KeyView, RaiseChoice, StoryView, raises, story};
use crate::base::{Asks, Console, Outcome, Who as _};
use crate::find::is_whole_key;
use crate::live::{self, View};

/// From so many keys on every one has a line of its own height, and there is a search.
const MANY: usize = 12;
const ON_A_PAGE: usize = 50;

/// The word in the address, the state, its name above the list.
const STATES: [(&str, KeyState, &str); 7] = [
    ("blocked", KeyState::Blocked, "Stopped by us"),
    ("at_cap", KeyState::AtCap, "Stopped"),
    ("near_cap", KeyState::NearCap, "Near their cap"),
    ("working", KeyState::Working, "Working"),
    ("unused", KeyState::Unused, "Not used yet"),
    ("expired", KeyState::Expired, "Expired"),
    ("paused", KeyState::Paused, "Paused"),
];

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Asked {
    q: String,
    state: String,
    /// The key whose row is open. Without it the first stopped one is, with it and empty none is.
    key: Option<String>,
    /// The number of the page.
    cursor: String,
}

#[derive(Serialize)]
struct Shown {
    summary: Summary,
    /// The last seven days, for the empty floor of an account without keys.
    days: Vec<Ms>,
    q: String,
    filters: Vec<Segment>,
    compact: bool,
    rows: Vec<Row>,
    caps: Vec<Micros>,
    balance: Micros,
    held: Micros,
    may_spend: Micros,
    paging: Option<Paging>,
    /// Where "Close" leads.
    close: String,
    /// The key that was changed just now.
    marked: Option<String>,
}

#[derive(Serialize)]
struct Summary {
    keys: usize,
    words: String,
}

#[derive(Serialize)]
struct Segment {
    href: String,
    name: &'static str,
    note: String,
    on: bool,
}

#[derive(Serialize)]
struct Row {
    #[serde(flatten)]
    key: KeyView,
    open: Option<Open>,
}

#[derive(Serialize)]
struct Open {
    #[serde(flatten)]
    story: StoryView,
    raise: Vec<RaiseChoice>,
}

#[derive(Serialize)]
struct Paging {
    from: usize,
    to: usize,
    total: usize,
    newer: Option<String>,
    older: Option<String>,
}

/// How much of a key the list shows, and finds it by.
const START: usize = 11;

pub(super) async fn page(who: Console, Asks(asked): Asks<Asked>) -> Outcome {
    if let Some(start) = asked.q.trim().get(..START).filter(|_| is_whole_key(asked.q.trim())) {
        // The whole key leaves the address too.
        return Ok(who.go(&query(&[("q", start), ("state", &asked.state)])));
    }
    let customer = who.customer().clone();
    let state = STATES.iter().find(|state| state.0 == asked.state);
    let filter = KeyFilter {
        text: asked.q.trim().chars().take(100).collect(),
        state: state.map(|state| state.1),
        page: asked.cursor.parse().unwrap_or(1),
        per_page: ON_A_PAGE,
        ..KeyFilter::default()
    };
    let (is_asked, wish) = (asked.key.is_some(), asked.key.and_then(|key| key.parse::<Id<Key>>().ok()));
    let shell = who.page("Keys").section(Section::Keys).live(live::address(&who, View::Whole));
    let text = filter.text.clone();
    let read = move |c: &blance_store::Conn| {
        let keys = blance_views::keys(c, &customer, &filter)?;
        let first = || keys.rows.iter().find(|row| row.key.state == KeyState::AtCap).map(|row| row.key.id);
        let open = wish.or_else(|| (!is_asked && keys.counts.all < MANY).then(first).flatten());
        let open = open.filter(|id| keys.rows.iter().any(|row| row.key.id == *id));
        let open = open.map(|id| blance_views::key(c, &customer, id, 7)).transpose()?;
        Ok((keys, open))
    };
    let read = who.web().store.read(read).await;
    let (shell, (keys, mut open)) = shell.need("Your keys", read).await?;

    let compact = keys.counts.all >= MANY;
    let zone = &who.customer().zone;
    let from = (keys.page - 1) * ON_A_PAGE;
    let address = |page: usize| query(&[("q", &text), ("state", &asked.state), ("cursor", &page.to_string())]);
    let paging = (keys.pages > 1).then(|| Paging {
        from: from + 1,
        to: from + keys.rows.len(),
        total: keys.found,
        newer: (keys.page > 1).then(|| address(keys.page - 1)),
        older: (keys.page < keys.pages).then(|| address(keys.page + 1)),
    });
    let days = if keys.counts.all == 0 { last_week(zone, who.web().store.now()) } else { Vec::new() };
    let summary = Summary { keys: keys.counts.all, words: words(&keys.counts) };
    let filters = if compact { segments(&keys, state.map(|state| state.1)) } else { Vec::new() };
    // Without any row the credit still stands on a scale.
    let mut caps: Vec<Micros> = keys.rows.iter().map(|row| row.key.cap_idr_micro).collect();
    if caps.is_empty() {
        caps.push(keys.balance_idr_micro.max(Micros::rupiah(1_000)));
    }
    let rows = keys.rows.into_iter().map(|row| {
        let is_open = open.as_ref().is_some_and(|open| open.row.key.id == row.key.id);
        let story_of = is_open.then(|| open.take()?.story).flatten();
        let raise = || raises(&row.raises(), row.key.cap_period);
        let open = story_of.map(|of| Open { raise: raise(), story: story(of) });
        Row { open, key: KeyView::new(row, zone) }
    });
    let shown = Shown {
        rows: rows.collect(),
        summary,
        days,
        filters,
        compact,
        caps,
        balance: keys.balance_idr_micro,
        held: keys.held_idr_micro,
        may_spend: keys.may_spend_idr_micro,
        paging,
        close: match query(&[("q", &text), ("state", &asked.state)]) {
            plain if plain.contains('?') => format!("{plain}&key="),
            plain => format!("{plain}?key="),
        },
        q: text,
        marked: who.what_changed(),
    };
    Ok(shell.show("web/keys/list.html", shown).await)
}

/// The beginnings of the last seven days, today last: the names over a floor on which nothing lies yet.
pub(crate) fn last_week(zone: &Zone, now: Ms) -> Vec<Ms> {
    (-6..=0).map(|n| zone.day_start_plus(now, n)).collect()
}

fn query(parts: &[(&str, &str)]) -> String {
    let parts = parts.iter().filter(|(name, value)| !(value.is_empty() || *name == "cursor" && *value == "1"));
    let query = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(parts).finish();
    if query.is_empty() { "/app/keys".to_owned() } else { format!("/app/keys?{query}") }
}

/// "1 stopped, 1 near its cap."
fn words(counts: &KeyCounts) -> String {
    if counts.waiting > 0 && counts.waiting == counts.all {
        return if counts.all == 1 { "It waits for credit." } else { "They wait for credit." }.to_owned();
    }
    let near = if counts.near_cap == 1 { "near its cap" } else { "near their cap" };
    let waiting = if counts.waiting == 1 { "waits for credit" } else { "wait for credit" };
    // While there is no credit it matters little how near a cap is.
    let near_cap = if counts.waiting > 0 { 0 } else { counts.near_cap };
    let parts: Vec<String> =
        [(counts.stopped(), "stopped"), (counts.expired, "expired"), (near_cap, near), (counts.waiting, waiting)]
            .into_iter()
            .filter(|(count, _)| *count > 0)
            .map(|(count, words)| format!("{count} {words}"))
            .collect();
    if parts.is_empty() { String::new() } else { format!("{}.", parts.join(", ")) }
}

/// All keys, and each state that some of them are in.
fn segments(keys: &Keys, chosen: Option<KeyState>) -> Vec<Segment> {
    let counts = &keys.counts;
    let count_of = |state| match state {
        KeyState::Blocked => counts.blocked,
        KeyState::AtCap => counts.at_cap,
        KeyState::NearCap => counts.near_cap,
        KeyState::Working => counts.working,
        KeyState::Unused => counts.unused,
        KeyState::Expired => counts.expired,
        KeyState::Paused => counts.paused,
    };
    let note = |keys: usize| count(u64::try_from(keys).unwrap_or(u64::MAX));
    let all = Segment { href: "/app/keys".to_owned(), name: "All", note: note(counts.all), on: chosen.is_none() };
    let of = |(word, state, name): &(&str, KeyState, &'static str)| {
        let (keys, on) = (count_of(*state), chosen == Some(*state));
        (keys > 0 || on).then(|| Segment { href: query(&[("state", word)]), name, note: note(keys), on })
    };
    std::iter::once(all).chain(STATES.iter().filter_map(of)).collect()
}
