//! Find or do: keys, models, pages, the id of a request or a payment, and what can be done with a key. It is a page; the
//! script shows the same in a window.

use std::time::Duration;

use blance_money::text::rupiah;
use blance_shapes::KeyState;
use blance_views::{Found, KeyFilter, KeyRow, RequestPage};
use serde::{Deserialize, Serialize};

use crate::base::{Asks, Console, Limit, Outcome, Pages, Who as _};

/// The script asks with every letter.
const ASKED: Limit = Limit { name: "find", most: 240, per: Duration::from_secs(60) };
/// Keys that come with things to do.
const KEYS: usize = 3;
/// Keys for a verb that names none.
const FOR_A_VERB: usize = 8;

pub(crate) fn pages() -> Pages {
    Pages::new().get("/app/find", page)
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Asked {
    q: String,
}

#[derive(Serialize)]
struct Shown {
    q: String,
    groups: Vec<Group>,
}

#[derive(Serialize)]
struct Group {
    name: &'static str,
    items: Vec<Item>,
}

#[derive(Default, Serialize)]
struct Item {
    name: String,
    href: String,
    note: String,
    tile: Option<u32>,
    mark: String,
    state: Option<KeyState>,
    waits: bool,
}

impl Item {
    fn new(mark: &str, name: impl Into<String>, href: impl Into<String>) -> Self {
        Self { name: name.into(), href: href.into(), mark: mark.to_owned(), ..Self::default() }
    }
}

/// Whether somebody pasted a whole API key into a search. It may be found, and it is never shown again.
pub(crate) fn is_whole_key(text: &str) -> bool {
    text.len() > 24 && text.starts_with(blance_accounts::TokenKind::ApiKey.prefix())
}

/// Where a search goes on with a whole key: to its row among the keys. Only its first characters, which every list shows, go
/// along, so the key itself leaves the address too.
pub(crate) fn row_of_key(text: &str) -> Option<String> {
    let start = is_whole_key(text).then(|| blance_accounts::shown_parts(text).0)?;
    let query = url::form_urlencoded::Serializer::new(String::new()).append_pair("q", &start).finish();
    Some(format!("/app/keys?{query}"))
}

async fn page(who: Console, Asks(asked): Asks<Asked>) -> Outcome {
    who.allow(ASKED, &who.customer().id.to_string())?;
    let q: String = asked.q.trim().chars().take(200).collect();
    let is_key = is_whole_key(&q);
    let text = verb(&q).map_or(q.as_str(), |(_, rest)| rest).to_owned();
    let (customer, whole) = (who.customer().clone(), q.clone());
    let read = who.web().store.read(move |c| {
        let mut found = blance_views::find(c, &customer, &text)?;
        if found.is_empty() && text != whole {
            found = blance_views::find(c, &customer, &whole)?;
        }
        // Without a name: the first keys of the list, or every key that the verb may fit.
        let few = KeyFilter { per_page: if whole.is_empty() { KEYS } else { 1_000 }, ..KeyFilter::default() };
        let first = if text.is_empty() { blance_views::keys(c, &customer, &few)?.rows } else { Vec::new() };
        Ok((found, first))
    });
    let (shell, (found, first)) = who.page("Find or do").need("The search", read.await).await?;
    let groups = if q.is_empty() { start(&who, &first) } else { results(&q, &found, &first) };
    let q = if is_key { String::new() } else { q };
    Ok(shell.show("web/find/page.html", Shown { q, groups }).await)
}

/// What stands there before anything is typed.
fn start(who: &Console, keys: &[KeyRow]) -> Vec<Group> {
    let api = who.web().config.api.to_string();
    let first = who.customer().username.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    let mut groups = vec![Group {
        name: "Do",
        items: vec![
            Item::new("+", "Add credit", "/app/money"),
            Item::new("+", "New key", "/app/keys/new"),
            Item { note: api, ..Item::new(">", "Connect your code", "/app/build") },
        ],
    }];
    if !keys.is_empty() {
        groups.push(Group { name: "Keys", items: keys.iter().map(|row| key(row, keys)).collect() });
    }
    let pages = vec![Item::new("?", "Docs", "/docs/"), Item::new(&first, "Account", "/app/account")];
    groups.push(Group { name: "Pages", items: pages });
    groups
}

/// The name of a key. Two may have the same one: then the last characters of each tell them apart.
fn name(row: &KeyRow, among: &[KeyRow]) -> String {
    let is_twin = among.iter().any(|other| other.key.id != row.key.id && other.key.name == row.key.name);
    if is_twin { format!("{} …{}", row.key.name, row.key.last4) } else { row.key.name.clone() }
}

fn key(row: &KeyRow, among: &[KeyRow]) -> Item {
    let shows_left = row.works() && !row.waits;
    Item {
        name: name(row, among),
        href: format!("/app/keys/{}", row.key.id),
        note: if shows_left { format!(", {} left", rupiah(row.key.left_idr_micro)) } else { String::new() },
        tile: Some(row.key.tile),
        state: Some(row.key.state),
        waits: row.waits,
        ..Item::default()
    }
}

/// "pause staging", "raise the cap of staging", "raise": the word for the action and the rest, which may be missing.
fn verb(text: &str) -> Option<(&'static str, &str)> {
    const VERBS: [(&str, &str); 7] = [
        ("raise the cap of", "raise"),
        ("raise the cap", "raise"),
        ("raise", "raise"),
        ("pause", "pause"),
        ("resume", "resume"),
        ("change", "edit"),
        ("delete", "delete"),
    ];
    let low = text.to_ascii_lowercase();
    let (word, action) = VERBS.iter().find(|(word, _)| low == *word || low.starts_with(&format!("{word} ")))?;
    Some((action, text.get(word.len()..)?.trim()))
}

/// What can be done with a key. Each address asks before anything happens.
fn actions(row: &KeyRow, among: &[KeyRow], only: Option<&str>) -> Vec<Item> {
    let (name, home) = (name(row, among), format!("/app/keys/{}", row.key.id));
    let act = |words: &str, page: &str| Item {
        tile: Some(row.key.tile),
        ..Item::new("", format!("{words} {name}"), format!("{home}{page}"))
    };
    let all = [
        ("raise", act("Raise the cap of", "/raise"), row.key.state != KeyState::Blocked),
        ("pause", act("Pause", "/pause"), !matches!(row.key.state, KeyState::Paused | KeyState::Blocked)),
        ("resume", act("Resume", ""), row.key.state == KeyState::Paused),
        ("edit", act("Change", "/edit"), true),
        ("delete", act("Delete", "/delete"), only == Some("delete")),
    ];
    all.into_iter()
        .filter(|(is, _, fits)| *fits && only.is_none_or(|only| only == *is))
        .map(|(_, item, _)| item)
        .collect()
}

fn results(q: &str, found: &Found, all: &[KeyRow]) -> Vec<Group> {
    let wish = verb(q).map(|(action, _)| action);
    let mut groups = Vec::new();
    let mut add = |name, items: Vec<Item>| {
        if !items.is_empty() {
            groups.push(Group { name, items });
        }
    };
    if let Some(page) = &found.request {
        let (id, note) = match page {
            RequestPage::Request(detail) => {
                let request = &detail.receipt.request;
                (request.id, format!("{}, {}", request.key_name, request.model))
            }
            RequestPage::Refused(detail) => (detail.group.id, format!("{}, refused", detail.group.key_name)),
        };
        add("Requests", vec![Item { note, ..Item::new("=", id.to_string(), format!("/app/requests/{id}")) }]);
    }
    if let Some(order) = &found.payment {
        let note = rupiah(blance_money::Micros::rupiah(order.amount_idr));
        add(
            "Payments",
            vec![Item { note, ..Item::new("+", order.id.to_string(), format!("/app/money/{}", order.id)) }],
        );
    }
    let few = found.keys.len() <= KEYS;
    let doing: Vec<Item> = found.keys.iter().take(KEYS).flat_map(|row| actions(row, &found.keys, wish)).collect();
    let keys = || found.keys.iter().map(|row| key(row, &found.keys)).collect();
    if wish.is_some() && !all.is_empty() {
        // Only the verb: the keys it fits, those that need it first.
        add("Do", all.iter().flat_map(|row| actions(row, all, wish)).take(FOR_A_VERB).collect());
        add("Keys", keys());
    } else if wish.is_some() {
        add("Do", doing);
        add("Keys", keys());
    } else {
        add("Keys", keys());
        add("Do", if few { doing } else { Vec::new() });
    }
    let model = |id: &String| Item {
        note: "See its requests".to_owned(),
        ..Item::new("M", id, with("/app/requests", "model", id))
    };
    add("Models", found.models.iter().map(model).collect());
    add("Pages", found.pages.iter().map(|page| Item::new(">", page.name, page.href)).collect());
    groups
}

fn with(path: &str, name: &str, value: &str) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new()).append_pair(name, value).finish();
    format!("{path}?{query}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wish_begins_with_its_verb() {
        assert_eq!(verb("Pause staging"), Some(("pause", "staging")));
        assert_eq!(verb("raise the cap of my app"), Some(("raise", "my app")));
        assert_eq!(verb("raise my-app"), Some(("raise", "my-app")));
        assert_eq!(verb("raiser"), None);
        assert_eq!(verb("delete"), Some(("delete", "")), "alone it lists the keys it fits");
    }
}
