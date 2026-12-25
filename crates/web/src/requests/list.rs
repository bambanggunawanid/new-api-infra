//! The list of requests: a drawing of the period, the filters, the rows day by day, and why some failed.

use blance_common::{Id, Key, Ms, Req};
use blance_money::Micros;
use blance_money::text::{count, plural, rupiah};
use blance_store::{Conn, StoreError};
use blance_ui::Section;
use blance_views::{
    Bar, DayGroup, Entry, KeyFilter, KeysUsed, ModelUse, RequestPage, Requests, StateFilter, StatusWord,
};
use serde::Serialize;

use super::causes::Causes;
use super::chart::{self, Hour, Model, Month, SkyKey};
use super::detail::Detail;
use super::filter::{Asked, DAYS, Filter, STATES};
use super::words::{Empty, PeriodWords, Totals, empty, period_words, totals};
use crate::base::{Asks, Broken, Console, Outcome, Who as _};
use crate::find::row_of_key;
use crate::home::{More, RUNNING, Running, running};
use crate::live::{self, View};

const ON_A_PAGE: usize = 25;
/// Keys with a colour of their own in the drawing. The others are one more.
const COLOURS: usize = 4;
/// Keys in the menu. An account with more finds the others through the list of keys.
const IN_THE_MENU: usize = 200;
/// Running requests in the list of those that run. Nobody has more at once, unless an operator allowed it.
const ALL_RUNNING: usize = 200;

#[derive(Serialize)]
struct Shown {
    totals: Totals,
    /// Whether anything was ever sent.
    is_used: bool,
    /// The drawing and its table. A list of what runs, or one that is empty for its state, has none.
    has_chart: bool,
    /// The code of the failure that the list is about.
    cause: Option<String>,
    hours: Vec<Hour>,
    by_day: bool,
    months: Vec<Month>,
    sky_keys: Vec<SkyKey>,
    models: Vec<Model>,
    /// Refused requests, which belong to no model.
    refused: u64,
    days: Vec<Day>,
    only_failed: bool,
    segments: [Segment; 2],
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
    running_more: Option<More>,
    held_idr_micro: Micros,
    groups: Vec<Group>,
    longest_ms: i64,
    empty: Empty,
    paging: Option<Paging>,
    detail: Option<Detail>,
    close: Option<String>,
    causes: Causes,
    broken: Broken,
}

#[derive(Serialize)]
struct Day {
    at: Ms,
    requests: u64,
    failed: u64,
    href: String,
    on: bool,
}

/// "All 4.405", "Failed 31": what the list would show without its state, or for that one.
#[derive(Serialize)]
struct Segment {
    href: String,
    name: &'static str,
    note: String,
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

#[derive(Serialize)]
struct Paging {
    from: Option<u64>,
    to: Option<u64>,
    total: Option<u64>,
    newer: Option<String>,
    older: Option<String>,
}

/// Everything the page asks at one moment.
struct Read {
    list: Requests,
    used: KeysUsed,
    models: Vec<ModelUse>,
    keys: Vec<MenuKey>,
    is_new: bool,
}

struct MenuKey {
    id: Id<Key>,
    name: String,
    last4: String,
}

pub(super) async fn page(who: Console, Asks(asked): Asks<Asked>) -> Outcome {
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
    let menu = KeyFilter { per_page: IN_THE_MENU, ..KeyFilter::default() };
    Ok(Read {
        used: blance_views::keys_used(c, who, &filter.asked, &list.bars, COLOURS)?,
        // Sums by model know no state, so they stand only where none is asked for.
        models: if filter.is_of_all() { blance_views::models_used(c, who, &filter.asked)? } else { Vec::new() },
        keys: blance_views::keys(c, who, &menu)?
            .rows
            .into_iter()
            .map(|row| MenuKey { id: row.key.id, name: row.key.name, last4: row.key.last4 })
            .collect(),
        is_new: list.around.sent == 0 && blance_views::status(c, who)?.is == StatusWord::Ready,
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
    if let Some(row) = row_of_key(asked.q.trim()) {
        return Ok(who.go(&row));
    }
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
    let Read { list, used, mut models, keys, is_new } = read;
    // The number beside a model is that of its requests, so they stand in this order.
    models.sort_by_key(|model| std::cmp::Reverse(model.requests));
    let zone = &who.customer().zone;
    let by_day = !list.bars_are_hours;
    let period = period_words(filter, who);
    let totals = totals(filter, &list, &period);
    let sent: u64 = list.bars.iter().map(|bar| bar.requests).sum();
    let key_name = filter.asked.key.map(|id| {
        let of_used = used.keys.iter().find(|key| key.id == id).map(|key| key.name.clone());
        let of_all = keys.iter().find(|key| key.id == id).map(|key| key.name.clone());
        of_all.or(of_used).unwrap_or_else(|| "A deleted key".to_owned())
    });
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
    let mut state_options = vec![choice("", "Any state")];
    state_options.extend(STATES.iter().map(|(state, name)| choice(state.as_str(), name)));

    let only_running = filter.asked.state == Some(StateFilter::Running);
    let shows_running = (filter.is_of_all() || only_running) && filter.after.is_none();
    let most = if only_running { ALL_RUNNING } else { RUNNING };
    let running = if shows_running { running(&list.running, most) } else { Vec::new() };
    let held = list.running.iter().map(|line| line.request.held_idr_micro).collect::<Vec<_>>();
    let days = days(who, filter, &list, is_new);
    let groups: Vec<Group> = list.groups.into_iter().map(|group| self::group(group, filter)).collect();
    let longest = groups.iter().flat_map(|group| &group.rows).filter_map(|row| match &row.entry {
        Entry::Request(line) => line.request.total_ms,
        Entry::Refused(_) => None,
    });
    Shown {
        is_used: !is_new,
        has_chart: !is_new && (sent > 0 || filter.is_of_all()),
        cause: filter.asked.cause.clone().filter(|_| list.totals.sent() > 0),
        months: if by_day { chart::months(&list.bars, zone) } else { Vec::new() },
        sky_keys: chart::sky_keys(&used, sent),
        models: models.into_iter().take(12).map(chart::model).collect(),
        refused: list.totals.refused,
        hours: match by_day {
            _ if is_new => Vec::new(),
            true => chart::by_day(&list.bars, used),
            false => chart::by_hour(&list.bars, used, &list.days, zone),
        },
        days,
        by_day,
        only_failed: filter.only_failed(),
        segments: [
            Segment {
                href: filter.with(&[("state", ""), ("cause", "")]),
                name: "All",
                note: count(list.around.sent),
                on: filter.is_of_all(),
            },
            Segment {
                href: filter.with(&[("state", "failed"), ("cause", "")]),
                name: "Failed",
                note: count(list.around.failed),
                on: filter.only_failed(),
            },
        ],
        q: String::new(),
        hidden: hidden(filter),
        key_value: filter.asked.key.map(|key| key.to_string()).unwrap_or_default(),
        key_options: key_options(filter, &keys, key_name.as_deref()),
        state_value: filter.asked.state.map_or("", StateFilter::as_str),
        state_options,
        day_value: filter.days,
        day_options,
        chips: chips(filter, key_name, &period),
        follows,
        held_idr_micro: list.held_idr_micro,
        running_more: if shows_running { More::of(held.into_iter(), most) } else { None },
        longest_ms: longest.max().unwrap_or(1),
        empty: if groups.is_empty() && running.is_empty() { empty(filter, is_new, &period) } else { Empty::default() },
        running,
        groups,
        paging: (newer.is_some() || older.is_some()).then_some(Paging {
            from: None,
            to: None,
            total: None,
            newer,
            older,
        }),
        close: detail.is_some().then(|| filter.here(None)),
        detail,
        causes: Causes::new(&list.causes, totals.failed, filter),
        totals,
        broken,
    }
}

/// The days below the drawing, each with the address of its requests.
fn days(who: &Console, filter: &Filter, list: &Requests, is_new: bool) -> Vec<Day> {
    let zone = &who.customer().zone;
    if is_new {
        let day = |at| Day { at, requests: 0, failed: 0, href: String::new(), on: false };
        return crate::keys::last_week(zone, who.web().store.now()).into_iter().map(day).collect();
    }
    let is_one = list.days.len() == 1 && !filter.asked_for_today_only();
    let day = |day: &blance_views::DaySum| {
        let href = if is_one {
            filter.with(&[("day", ""), ("from", ""), ("to", "")])
        } else {
            filter.with(&[("days", ""), ("from", ""), ("to", ""), ("day", &day.date)])
        };
        let of_day = |bar: &&Bar| blance_views::date(zone, bar.at) == day.date;
        let sum = |sum: (u64, u64), bar: &Bar| (sum.0 + bar.requests, sum.1 + bar.failed);
        let (requests, failed) = list.bars.iter().filter(of_day).fold((0, 0), sum);
        Day { at: day.starts_at, requests, failed, href, on: is_one }
    };
    list.days.iter().map(day).collect()
}

/// The keys of the menu. Two keys may have the same name: then the end of each tells them apart.
fn key_options(filter: &Filter, keys: &[MenuKey], chosen: Option<&str>) -> Vec<Choice> {
    let mut options = vec![choice("", "All keys")];
    if let (Some(id), Some(name)) = (filter.asked.key, chosen)
        && !keys.iter().any(|key| key.id == id)
    {
        options.push(choice(&id.to_string(), name));
    }
    options.extend(keys.iter().map(|key| {
        let is_twin = keys.iter().any(|other| other.id != key.id && other.name == key.name);
        let name = if is_twin { format!("{} …{}", key.name, key.last4) } else { key.name.clone() };
        choice(&key.id.to_string(), &name)
    }));
    options
}

fn choice(value: &str, name: &str) -> Choice {
    Choice { value: value.to_owned(), name: name.to_owned() }
}

fn group(group: DayGroup, filter: &Filter) -> Group {
    let row = |entry: Entry| {
        let id = match &entry {
            Entry::Request(line) => line.request.id,
            Entry::Refused(group) => group.id,
        };
        Row { href: filter.here(Some(id)), open: filter.open == Some(id), entry }
    };
    let day = &group.day;
    let words = if filter.only_failed() {
        format!("{} failed", count(day.usage.requests + day.refused))
    } else {
        let requests = plural(day.usage.requests + day.refused, "request", "requests");
        format!("{requests}, {}", rupiah(day.usage.cost_idr_micro))
    };
    Group { at: day.starts_at, words, rows: group.rows.into_iter().map(row).collect() }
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
