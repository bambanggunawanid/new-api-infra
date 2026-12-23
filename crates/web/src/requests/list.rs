//! The list of requests: a drawing of the period, the filters, the rows day by day, and why some failed.

use axum::extract::Query;
use blance_common::{Id, Key, Ms, Req};
use blance_money::Micros;
use blance_money::text::{count, plural, rupiah};
use blance_shapes::RequestState;
use blance_store::{Conn, StoreError};
use blance_ui::Section;
use blance_views::{
    Bar, Cause, DayGroup, Entry, KeyFilter, KeysUsed, ModelUse, Period, RequestLine, RequestPage, Requests,
    StateFilter, StatusWord,
};
use serde::Serialize;

use super::detail::Detail;
use super::filter::{Asked, DAYS, Filter, STATES};
use crate::base::{Broken, Console, Outcome, Who as _};
use crate::home::{Running, running};
use crate::live::{self, View};

const ON_A_PAGE: usize = 25;
/// Keys with a colour of their own in the drawing. The others are one more.
const COLOURS: usize = 4;
/// Keys in the menu. An account with more finds the others through the list of keys.
const IN_THE_MENU: usize = 200;

#[derive(Serialize)]
struct Shown {
    totals: Totals,
    /// The code of the failure that the list is about.
    cause: Option<String>,
    hours: Vec<Hour>,
    by_day: bool,
    months: Vec<Month>,
    sky_keys: Vec<SkyKey>,
    models: Vec<Model>,
    days: Vec<Day>,
    only_failed: bool,
    all_href: String,
    failed_href: String,
    q: String,
    hidden: Vec<Hidden>,
    key_options: Vec<Choice>,
    key_value: String,
    state_options: Vec<Choice>,
    state_value: &'static str,
    day_options: Vec<Choice>,
    day_value: &'static str,
    chips: Vec<Chip>,
    follows: bool,
    running: Vec<Running>,
    held_idr_micro: Micros,
    groups: Vec<Group>,
    longest_ms: i64,
    empty: Empty,
    paging: Option<Paging>,
    detail: Option<Detail>,
    close: Option<String>,
    causes: Vec<CauseRow>,
    broken: Broken,
}

#[derive(Serialize)]
struct Totals {
    requests: u64,
    failed: u64,
    words: String,
    failed_words: String,
    /// "8.213.400 tokens in, 512.300 out, Rp 79.878."
    sums: String,
}

#[derive(Serialize)]
struct Hour {
    requests: u64,
    failed: u64,
    by: Vec<u64>,
}

/// Where a month begins in the drawing.
#[derive(Serialize)]
struct Month {
    x: String,
    name: String,
}

/// A number, or the word for a pattern that belongs to no key.
#[derive(Serialize)]
#[serde(untagged)]
enum Tile {
    Key(u32),
    Word(&'static str),
}

#[derive(Serialize)]
struct SkyKey {
    name: String,
    tile: Tile,
    requests: u64,
}

#[derive(Serialize)]
struct Model {
    name: String,
    requests: u64,
    by: Vec<(u32, u64)>,
}

#[derive(Serialize)]
struct Day {
    at: Ms,
    requests: u64,
    failed: u64,
    href: String,
    on: bool,
}

#[derive(Serialize)]
struct Hidden {
    name: &'static str,
    value: String,
}

#[derive(Serialize)]
struct Choice {
    value: String,
    name: String,
}

#[derive(Serialize)]
struct Chip {
    words: String,
    href: String,
}

#[derive(Serialize)]
struct Group {
    at: Ms,
    words: String,
    rows: Vec<Row>,
}

#[derive(Serialize)]
struct Row {
    #[serde(flatten)]
    entry: Entry,
    href: String,
    open: bool,
}

#[derive(Default, Serialize)]
struct Empty {
    words: String,
    href: String,
    link: &'static str,
}

#[derive(Serialize)]
struct Paging {
    from: Option<u64>,
    to: Option<u64>,
    total: Option<u64>,
    newer: Option<String>,
    older: Option<String>,
}

#[derive(Serialize)]
struct CauseRow {
    #[serde(flatten)]
    cause: Cause,
    href: String,
}

/// Everything the page asks at one moment.
struct Read {
    list: Requests,
    used: KeysUsed,
    models: Vec<ModelUse>,
    keys: Vec<(Id<Key>, String)>,
    is_new: bool,
}

pub(super) async fn page(who: Console, Query(asked): Query<Asked>) -> Outcome {
    let customer = who.customer().clone();
    if !asked.q.trim().is_empty() {
        return look_for(&who, &asked).await;
    }
    let filter = Filter::read(&asked, &customer.zone);
    let follows = filter.is_plain() && filter.open.is_none();
    let view = if follows { View::Parts } else { View::Whole };
    let shell = who.page("Requests").section(Section::Requests).live(live::address(&who, view));
    let wish = filter.clone();
    let read = who.web().store.read(move |c| everything(c, &customer, &wish)).await;
    let (shell, read) = shell.need("Your requests", read).await?;

    let mut broken = Broken::new(&who);
    let detail = match filter.open {
        Some(id) => broken.or("detail", opened(&who, id).await).flatten(),
        None => None,
    };
    let shown = shown(&who, &filter, read, detail, follows, broken);
    Ok(shell.show("web/requests/list.html", shown).await)
}

fn everything(c: &Conn, who: &blance_accounts::Customer, filter: &Filter) -> Result<Read, StoreError> {
    let list = blance_views::requests(c, who, &filter.asked, filter.after.as_ref(), ON_A_PAGE)?;
    let sent: u64 = list.bars.iter().map(|bar| bar.requests).sum();
    let menu = KeyFilter { per_page: IN_THE_MENU, ..KeyFilter::default() };
    Ok(Read {
        used: blance_views::keys_used(c, who, &filter.asked, &list.bars, COLOURS)?,
        models: if filter.only_failed() { Vec::new() } else { blance_views::models_used(c, who, &filter.asked)? },
        keys: blance_views::keys(c, who, &menu)?.rows.into_iter().map(|row| (row.key.id, row.key.name)).collect(),
        is_new: sent == 0 && list.running.is_empty() && blance_views::status(c, who)?.is == StatusWord::Ready,
        list,
    })
}

/// The request beside the list. One that does not exist leaves the list alone.
async fn opened(who: &Console, id: Id<Req>) -> Result<Option<Detail>, StoreError> {
    let customer = who.customer().clone();
    let found: Result<RequestPage, _> = who.web().store.read(move |c| blance_views::request(c, &customer, id)).await;
    match found {
        Ok(page) => Ok(Some(Detail::new(page, &who.customer().zone))),
        Err(StoreError::NotFound(_)) => Ok(None),
        Err(error) => Err(error),
    }
}

/// The search field: the id of a request opens it, the name of one model filters by it, and everything else is a question
/// for the page that finds things.
async fn look_for(who: &Console, asked: &Asked) -> Outcome {
    let text: String = asked.q.trim().chars().take(100).collect();
    let filter = Filter::read(asked, &who.customer().zone);
    if let Ok(id) = text.parse::<Id<Req>>() {
        return Ok(who.go(&format!("/app/requests/{id}")));
    }
    let (customer, low) = (who.customer().clone(), text.to_lowercase());
    let models = who.web().store.read(move |c| blance_views::models(c, &customer, customer.country)).await?;
    let mut fits: Vec<String> = models.into_iter().map(|card| card.id).filter(|id| id.contains(&low)).collect();
    if let Some(exact) = fits.iter().position(|id| *id == low) {
        fits = vec![fits.swap_remove(exact)];
    }
    if let [model] = fits.as_slice() {
        return Ok(who.go(&filter.with(&[("model", model)])));
    }
    let query = url::form_urlencoded::Serializer::new(String::new()).append_pair("q", &text).finish();
    Ok(who.go(&format!("/app/find?{query}")))
}

fn shown(who: &Console, filter: &Filter, read: Read, detail: Option<Detail>, follows: bool, broken: Broken) -> Shown {
    let Read { list, used, models, keys, is_new } = read;
    let zone = &who.customer().zone;
    let by_day = !list.bars_are_hours;
    let (sent, failed) = list.bars.iter().fold((0, 0), |sum, bar| (sum.0 + bar.requests, sum.1 + bar.failed));
    let rows = list.groups.iter().map(|group| group.rows.len()).sum::<usize>();
    let period = period_words(filter, who);
    let key_name = filter.asked.key.map(|id| {
        let of_used = used.keys.iter().find(|key| key.id == id).map(|key| key.name.clone());
        let of_all = keys.iter().find(|key| key.0 == id).map(|key| key.1.clone());
        of_all.or(of_used).unwrap_or_else(|| "A deleted key".to_owned())
    });
    let empty = if rows == 0 { empty(filter, is_new, &period) } else { Empty::default() };
    let newer = filter.after.is_some().then(|| filter.with(&[]));
    let older = list.next.as_ref().map(|next| {
        let address = filter.with(&[]);
        format!("{address}{}cursor={next}", if address.contains('?') { '&' } else { '?' })
    });
    let day_options = {
        let mut options: Vec<Choice> = DAYS.iter().map(|(value, name)| choice(value, name)).collect();
        if filter.days.is_empty() {
            options.insert(0, choice("", &period.name));
        }
        options
    };
    let mut key_options = vec![choice("", "All keys")];
    if let (Some(id), Some(name)) = (filter.asked.key, &key_name)
        && !keys.iter().any(|key| key.0 == id)
    {
        key_options.push(choice(&id.to_string(), name));
    }
    key_options.extend(keys.iter().map(|(id, name)| choice(&id.to_string(), name)));
    let mut state_options = vec![choice("", "Any state")];
    state_options.extend(STATES.iter().map(|(state, name)| choice(state.as_str(), name)));

    let running_rows = running(&list.running, 8);
    let shows_running = matches!(filter.asked.state, None | Some(StateFilter::Running)) && filter.after.is_none();
    let groups: Vec<Group> = list.groups.into_iter().filter_map(|group| self::group(group, filter)).collect();
    let longest = groups.iter().flat_map(|group| &group.rows).filter_map(|row| match &row.entry {
        Entry::Request(line) => line.request.total_ms,
        Entry::Refused(_) => None,
    });
    Shown {
        totals: totals(filter, &list.totals, sent, failed, &period),
        cause: filter.asked.cause.clone().filter(|_| list.totals.sent() > 0),
        months: if by_day { months(&list.bars, zone) } else { Vec::new() },
        sky_keys: sky_keys(&used, sent),
        models: models.into_iter().take(12).map(model).collect(),
        days: if is_new {
            let day = |at| Day { at, requests: 0, failed: 0, href: String::new(), on: false };
            crate::keys::last_week(zone, who.web().store.now()).into_iter().map(day).collect()
        } else {
            list.days
                .iter()
                .map(|day| {
                    let is_one = list.days.len() == 1 && !filter.asked_for_today_only();
                    let href = if is_one {
                        filter.with(&[("day", ""), ("from", ""), ("to", "")])
                    } else {
                        filter.with(&[("days", ""), ("from", ""), ("to", ""), ("day", &day.date)])
                    };
                    let at = day.starts_at;
                    let of_day = |bar: &&Bar| blance_views::date(zone, bar.at) == day.date;
                    let (requests, failed) = list
                        .bars
                        .iter()
                        .filter(of_day)
                        .fold((0, 0), |sum, bar| (sum.0 + bar.requests, sum.1 + bar.failed));
                    Day { at, requests, failed, href, on: is_one }
                })
                .collect()
        },
        hours: if is_new { Vec::new() } else { hours(&list.bars, used, (!by_day).then_some(zone)) },
        by_day,
        only_failed: filter.only_failed(),
        all_href: filter.with(&[("state", ""), ("cause", "")]),
        failed_href: filter.with(&[("state", "failed"), ("cause", "")]),
        q: String::new(),
        hidden: hidden(filter),
        key_value: filter.asked.key.map(|key| key.to_string()).unwrap_or_default(),
        key_options,
        state_value: filter.asked.state.map_or("", StateFilter::as_str),
        state_options,
        day_value: filter.days,
        day_options,
        chips: chips(filter, key_name, &period),
        follows,
        held_idr_micro: list.held_idr_micro,
        running: if shows_running { running_rows } else { Vec::new() },
        longest_ms: longest.max().unwrap_or(1),
        groups,
        empty,
        paging: (newer.is_some() || older.is_some()).then_some(Paging {
            from: None,
            to: None,
            total: None,
            newer,
            older,
        }),
        close: detail.is_some().then(|| filter.here(None)),
        detail,
        causes: list.causes.into_iter().map(|cause| cause_row(cause, filter)).collect(),
        broken,
    }
}

fn choice(value: &str, name: &str) -> Choice {
    Choice { value: value.to_owned(), name: name.to_owned() }
}

/// A period in the sentences of the page.
struct PeriodWords {
    /// "this week", "on 22 Dec 2026"
    when: String,
    /// "7 days", "22 Dec 2026"
    name: String,
}

fn period_words(filter: &Filter, who: &Console) -> PeriodWords {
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

fn totals(filter: &Filter, of: &blance_views::Totals, sent: u64, failed: u64, period: &PeriodWords) -> Totals {
    let failed_words = match failed {
        0 => String::new(),
        _ if filter.asked.cause.is_some() || !matches!(filter.asked.state, None | Some(StateFilter::Failed)) => {
            String::new()
        }
        failed => format!("{} failed, at no cost.", count(failed)),
    };
    let usage = &of.usage;
    let words = match (of.sent(), &filter.asked.cause, filter.asked.state) {
        (0, _, _) if !filter.is_plain() => "No request matches.".to_owned(),
        (0, _, _) => "No requests yet.".to_owned(),
        (times, Some(_), _) => format!("{} failed.", plural(times, "request", "requests")),
        (_, None, None | Some(StateFilter::Failed)) => {
            format!("{} {}.", plural(if sent > 0 { sent } else { of.running }, "request", "requests"), period.when)
        }
        (times, None, _) => format!("{} {}.", plural(times, "request", "requests"), period.when),
    };
    let tokens = usage.input_tokens + usage.output_tokens;
    let sums = if tokens == 0 || filter.only_failed() {
        String::new()
    } else {
        let (sent, written) = (count(usage.input_tokens), count(usage.output_tokens));
        format!("{sent} tokens in, {written} out, {}.", rupiah(usage.cost_idr_micro))
    };
    Totals { requests: sent, failed, words, failed_words, sums }
}

/// The bars with the requests of each key, and the rest as one more.
/// An account that was made in the afternoon has no bars before: its first day begins at midnight all the same, because
/// a day is 24 columns.
fn hours(bars: &[Bar], used: KeysUsed, zone: Option<&blance_common::Zone>) -> Vec<Hour> {
    let before = zone.zip(bars.first()).map_or(0, |(zone, first)| zone.civil(first.at).hour);
    let empty = (0..before).map(|_| Hour { requests: 0, failed: 0, by: Vec::new() });
    let has_rest = has_rest(&used, bars.iter().map(|bar| bar.requests).sum());
    let hour = |(bar, mut by): (&Bar, Vec<u64>)| {
        if has_rest {
            by.push(bar.requests.saturating_sub(by.iter().sum()));
        }
        Hour { requests: bar.requests, failed: bar.failed, by }
    };
    empty.chain(bars.iter().zip(used.bars).map(hour)).collect()
}

fn has_rest(used: &KeysUsed, sent: u64) -> bool {
    used.keys.iter().map(|key| key.requests).sum::<u64>() < sent
}

fn sky_keys(used: &KeysUsed, sent: u64) -> Vec<SkyKey> {
    let named: u64 = used.keys.iter().map(|key| key.requests).sum();
    let key = |key: &blance_views::KeyUse| SkyKey {
        name: key.name.clone(),
        tile: Tile::Key(key.tile),
        requests: key.requests,
    };
    let mut keys: Vec<SkyKey> = used.keys.iter().map(key).collect();
    if has_rest(used, sent) {
        keys.push(SkyKey { name: "Other keys".to_owned(), tile: Tile::Word("other"), requests: sent - named });
    }
    keys
}

/// Names for the first days of the months, without those that would touch the edge or each other.
fn months(bars: &[Bar], zone: &blance_common::Zone) -> Vec<Month> {
    let mut months = Vec::new();
    for (n, bar) in bars.iter().enumerate() {
        let day = zone.civil(bar.at);
        // From a year on only every third month has room.
        let has_room = bars.len() < 200 || day.month % 3 == 1;
        if day.day == 1 && has_room && (n * 100) / bars.len().max(1) < 94 {
            let name = blance_common::month_name(day.month).get(..3).unwrap_or_default().to_owned();
            let x = format!("{:.2}%", n as f64 * 100.0 / bars.len() as f64);
            months.push(Month { x, name: if day.month == 1 { format!("{name} {}", day.year) } else { name } });
        }
    }
    months
}

fn model(of: ModelUse) -> Model {
    let by = of.by.iter().map(|part| (part.tile, part.requests)).collect();
    Model { name: of.name, requests: of.requests, by }
}

fn group(group: DayGroup, filter: &Filter) -> Option<Group> {
    // What runs stands above the list.
    let runs = |entry: &Entry| matches!(entry, Entry::Request(RequestLine { request, .. }) if request.state == RequestState::Running);
    let row = |entry: Entry| {
        let id = match &entry {
            Entry::Request(line) => line.request.id,
            Entry::Refused(group) => group.id,
        };
        Row { href: filter.here(Some(id)), open: filter.open == Some(id), entry }
    };
    let rows: Vec<Row> = group.rows.into_iter().filter(|entry| !runs(entry)).map(row).collect();
    let day = &group.day;
    let words = if filter.only_failed() {
        format!("{} failed", count(day.usage.requests + day.refused))
    } else {
        let requests = plural(day.usage.requests + day.refused, "request", "requests");
        format!("{requests}, {}", rupiah(day.usage.cost_idr_micro))
    };
    (!rows.is_empty()).then_some(Group { at: day.starts_at, words, rows })
}

fn cause_row(cause: Cause, filter: &Filter) -> CauseRow {
    let key = cause.key_id.map(|key| key.to_string()).unwrap_or_default();
    CauseRow { href: filter.with(&[("state", "failed"), ("cause", &cause.code), ("key", &key)]), cause }
}

/// What the form does not ask for and has to keep: a day, a model, a cause.
fn hidden(filter: &Filter) -> Vec<Hidden> {
    ["day", "from", "to", "model", "cause"]
        .into_iter()
        .filter_map(|name| Some(Hidden { name, value: filter.part(name)?.to_owned() }))
        .collect()
}

fn chips(filter: &Filter, key_name: Option<String>, period: &PeriodWords) -> Vec<Chip> {
    let mut chips = Vec::new();
    let mut chip = |words: String, off: &[(&'static str, &str)]| chips.push(Chip { words, href: filter.with(off) });
    if filter.days.is_empty() {
        chip(period.name.clone(), &[("day", ""), ("from", ""), ("to", "")]);
    }
    if let Some(name) = key_name {
        chip(name, &[("key", "")]);
    }
    if let Some(model) = &filter.asked.model {
        chip(model.clone(), &[("model", "")]);
    }
    if filter.asked.cause.is_some() {
        chip("One cause".to_owned(), &[("cause", "")]);
    }
    chips
}

/// What a list without rows says, and where to look instead (PAR-070).
fn empty(filter: &Filter, is_new: bool, period: &PeriodWords) -> Empty {
    let says = |words: String, href: String, link| Empty { words, href, link };
    if is_new {
        let words = "Every request shows here while it runs, with its cost.".to_owned();
        return says(words, "/app/build".to_owned(), "Connect your code");
    }
    if filter.after.is_some() {
        return says("There is nothing older.".to_owned(), filter.with(&[]), "Show the newest");
    }
    let is_narrow = filter.asked.key.is_some() || filter.asked.model.is_some() || filter.asked.cause.is_some();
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
