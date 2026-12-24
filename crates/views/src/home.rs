//! The first page: how much is left, what runs, what needs somebody (PAR-034 to 044), and what stands on every page.

use std::cmp::Reverse;
use std::collections::HashMap;

use blance_accounts::{AccountState, Customer};
use blance_common::{Ms, UserId};
use blance_money::Micros;
use blance_shapes::{Balance, Floor, KeyState, OrderState, RequestState};
use blance_store::catalogue::Model;
use blance_store::facts::BROUGHT_NOTHING;
use blance_store::names::ModelState;
use blance_store::switches::Target;
use blance_store::{Conn, StoreError, facts};
use rusqlite::OptionalExtension as _;
use serde::Serialize;

use crate::days::{DAY, HOUR, Span};
use crate::keys::{KeyCounts, KeyRow, ModelShare, is_stopped, load_with, models_of, newest};
use crate::log::{self, Query};
use crate::pace::Raise;
use crate::pace::Spending;
use crate::payments::{self, Payment};
use crate::requests::{Entry, RequestLine, first_moment};
use crate::short::{Short, short};
use crate::{floor, pace};

/// Everything on Home.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Home {
    pub floor: Floor,
    pub balance: Balance,
    pub status: Status,
    /// Three steps instead of a floor full of tiles, until the first request.
    pub steps: Option<Steps>,
    /// What needs somebody, the most urgent first, each with its repair.
    pub problems: Vec<Problem>,
    /// Keys that need somebody too and are not among the problems.
    pub more_keys: Option<MoreKeys>,
    /// The keys in the order of the list of keys: the first eight, and those that spent most of the floor.
    pub keys: Vec<KeyRow>,
    pub counts: KeyCounts,
    pub running: Vec<RequestLine>,
    /// The newest that ended or were refused.
    pub finished: Vec<Entry>,
    /// Spending by model in the days of the floor, the largest first.
    pub models: Vec<ModelShare>,
    pub low: Option<Low>,
}

/// One word about the account.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusWord {
    /// Nothing was ever sent.
    Ready,
    Working,
    /// The balance is empty, or too low for what this account sends.
    Refusing,
    /// The newest request was refused because it could cost more than there is. Smaller ones may pass.
    Short,
    /// Requests of everybody are paused.
    Paused,
    /// This account is on hold.
    OnHold,
}

/// The sentence above the floor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Status {
    pub is: StatusWord,
    pub running: u32,
    /// When the newest answer ended. Failures are none.
    pub last_answer_at: Option<Ms>,
    /// Since when requests are paused.
    pub since: Option<Ms>,
    /// What we say about the pause.
    pub says: Option<String>,
    /// What the newest request could have cost, when it was refused for want of credit and nothing was answered since.
    pub needed_idr_micro: Option<Micros>,
}

/// Keys beyond the first five that need somebody.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct MoreKeys {
    pub count: usize,
    /// What is the matter with all of them. `None`: different things.
    pub state: Option<KeyState>,
}

/// What a new account has done already (PAR-034).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Steps {
    pub credit: bool,
    pub key: bool,
}

/// Something that needs the customer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "is")]
pub enum Problem {
    /// Stopped by us: contact support.
    KeyBlocked { key: Box<KeyRow> },
    /// Stopped at its cap: raise it.
    KeyAtCap { key: Box<KeyRow>, raise: Vec<Raise> },
    /// Near its cap: raise it before it stops.
    KeyNearCap { key: Box<KeyRow>, raise: Vec<Raise> },
    /// Open the payment and pay.
    PaymentWaiting { order: Box<Payment> },
    /// Money arrived that does not fit the payment: we look at it.
    PaymentChecked { order: Box<Payment> },
    /// A payment of the last day failed: try again.
    PaymentFailed { order: Box<Payment> },
    /// No confirmed address: add one, or a lost password cannot be set again.
    NoEmail,
    /// A model that this account used in the last seven days is paused by us.
    ModelDown { model: String, since: Ms, says: Option<String> },
    /// One of them will be switched off by its maker within thirty days.
    ModelRetires { model: String, at: Ms },
    /// One of them was switched off by its maker: choose another one.
    ModelRetired { model: String, at: Ms },
}

/// The banner about the balance on every page (PAR-006, PAR-007).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "is")]
pub enum Low {
    /// Requests are refused until credit is added.
    Empty,
    /// The same, although a little is left.
    TooLow,
    /// "About N days of credit left". 0: less than a day.
    Days { days: i32 },
}

const PROBLEM_KEYS: usize = 5;

/// Home.
pub fn home(c: &Conn, who: &Customer) -> Result<Home, StoreError> {
    let (floor, spending) = floor::with_spending(c, who.user, &who.zone)?;
    let balance = facts::balance(c, who.user)?;
    let mut keys = load_with(c, who.user, &who.zone, &spending)?;
    keys.sort_by_cached_key(KeyRow::rank);
    let counts = KeyCounts::of(&keys);
    let end = who.zone.day_start_plus(c.now(), 1);
    let query = Query::new(Some(who.user), Span { from: first_moment(c, who)?, to: end });
    let running: Vec<RequestLine> = log::running(c, &query)?;
    // Running ones stand among the newest too.
    let mut finished = newest(c, &query, 8 + running.len())?;
    finished.retain(|entry| !matches!(entry, Entry::Request(line) if line.request.state == RequestState::Running));
    finished.truncate(8);
    let is_new = !was_used(c, who.user)?;
    let credit = had_credit(&floor);
    let models = models_of(c, &spending, floor.days.len());
    Ok(Home {
        status: status(c, who, &balance, is_new)?,
        steps: is_new.then_some(Steps { credit, key: counts.all > 0 }),
        problems: problems(c, who, &keys, &spending)?,
        more_keys: more_keys(&keys),
        running,
        finished,
        models,
        low: low(c, &floor, &balance, short(c, who.user, &who.zone, &balance)?),
        keys: shown(keys, &floor),
        counts,
        balance,
        floor,
    })
}

/// Whether anything was ever sent, also when all of it was refused.
pub(crate) fn was_used(c: &Conn, user: UserId) -> Result<bool, StoreError> {
    let sql = "SELECT EXISTS (SELECT 1 FROM usage_hours WHERE user_id = ?1)
                   OR EXISTS (SELECT 1 FROM holds WHERE user_id = ?1)
                   OR EXISTS (SELECT 1 FROM refusals WHERE user_id = ?1)";
    Ok(c.prepare_cached(sql)?.query_row([user], |r| r.get(0))?)
}

/// When the newest answer ended. The hourly totals say where to look: a client that is refused or fails for a week leaves
/// nothing but that behind. Of an hour whose requests are gone its beginning.
pub(crate) fn last_answer(c: &Conn, user: UserId) -> Result<Option<Ms>, StoreError> {
    let sql = "SELECT hour FROM usage_hours WHERE user_id = ?1 AND requests > failed ORDER BY hour DESC LIMIT 1";
    let hour: Option<Ms> = c.prepare_cached(sql)?.query_row([user], |r| r.get(0)).optional()?;
    let Some(hour) = hour else { return Ok(None) };
    // The one that began last need not be the one that ended last, but nearly.
    let sql = format!(
        "SELECT max(ended_at) FROM (SELECT r.ended_at FROM requests r WHERE r.user_id = ?1 AND r.started_at >= ?2
             AND r.started_at < ?3 AND r.state <> 'running' AND NOT {BROUGHT_NOTHING}
             ORDER BY r.started_at DESC LIMIT 50)"
    );
    let end = Ms::new(hour.get() + HOUR);
    let ended: Option<Ms> = c.prepare_cached(&sql)?.query_row((user, hour, end), |r| r.get(0))?;
    Ok(ended.or(Some(hour)))
}

/// The first keys of the list, and the eight that spent most in the days of the floor, because its legend names those.
fn shown(keys: Vec<KeyRow>, floor: &Floor) -> Vec<KeyRow> {
    let mut spent: HashMap<_, Micros> = HashMap::new();
    for part in floor.days.iter().flat_map(|day| &day.spent) {
        let sum = spent.entry(part.key_id).or_default();
        *sum = sum.saturating_add(part.amount_idr_micro);
    }
    let mut most: Vec<_> = spent.into_iter().map(|(key, amount)| (Reverse(amount), key)).collect();
    most.sort_unstable();
    most.truncate(8);
    let is_among = |row: &KeyRow| most.iter().any(|(_, key)| *key == row.key.id);
    keys.into_iter().enumerate().filter(|(n, row)| *n < 8 || is_among(row)).map(|(_, row)| row).collect()
}

fn had_credit(floor: &Floor) -> bool {
    !floor.credits.is_empty() || floor.opening_idr_micro.is_positive()
}

pub(crate) fn status(c: &Conn, who: &Customer, balance: &Balance, is_new: bool) -> Result<Status, StoreError> {
    let catalogue = c.catalogue();
    let now = c.now();
    let pause = catalogue.switch(&Target::All, now).or_else(|| catalogue.switch(&Target::Customer(who.id), now));
    let short = short(c, who.user, &who.zone, balance)?;
    let is = if who.state != AccountState::Active {
        StatusWord::OnHold
    } else if pause.is_some() {
        StatusWord::Paused
    } else if is_new {
        StatusWord::Ready
    } else {
        match short {
            Some(Short { refuses_all: true, .. }) => StatusWord::Refusing,
            Some(_) => StatusWord::Short,
            None => StatusWord::Working,
        }
    };
    Ok(Status {
        is,
        running: balance.running_requests,
        last_answer_at: last_answer(c, who.user)?,
        since: pause.map(|p| p.set_at),
        says: pause.and_then(|p| p.public_text.clone()),
        needed_idr_micro: short.and_then(|short| short.needed),
    })
}

fn low(c: &Conn, floor: &Floor, balance: &Balance, short: Option<Short>) -> Option<Low> {
    match short {
        Some(Short { needed: None, .. }) => return Some(Low::Empty),
        Some(Short { refuses_all: true, .. }) => return Some(Low::TooLow),
        _ => {}
    }
    if floor.too_early {
        return None;
    }
    let days = pace::days_left(balance.balance_idr_micro, floor.pace_idr_micro)?;
    (days < i32::try_from(c.settings().home.low_days).unwrap_or(0)).then_some(Low::Days { days })
}

/// The list "Needs you": keys first, because somebody's program waits for them.
fn problems(c: &Conn, who: &Customer, keys: &[KeyRow], spending: &Spending) -> Result<Vec<Problem>, StoreError> {
    let mut problems: Vec<Problem> = keys
        .iter()
        .filter(|row| row.needs_me())
        .take(PROBLEM_KEYS)
        .map(|row| {
            let key = Box::new(row.clone());
            match row.key.state {
                KeyState::Blocked => Problem::KeyBlocked { key },
                KeyState::AtCap => Problem::KeyAtCap { key, raise: row.raises() },
                _ => Problem::KeyNearCap { key, raise: row.raises() },
            }
        })
        .collect();
    let now = c.now();
    for order in payments::open(c, who.user)? {
        let order = Box::new(order);
        if order.state == OrderState::NeedsReview {
            problems.push(Problem::PaymentChecked { order });
        } else if order.expires_at > now {
            problems.push(Problem::PaymentWaiting { order });
        }
    }
    let newest = payments::of_user(c, who.user, None, 1)?.rows.pop();
    if let Some(order) = newest.filter(|o| o.state == OrderState::Failed && now.get() - o.started_at.get() < DAY) {
        problems.push(Problem::PaymentFailed { order: Box::new(order) });
    }
    let confirmed: bool = c
        .prepare_cached("SELECT email_enc IS NOT NULL AND email_verified_at IS NOT NULL FROM users WHERE id = ?1")?
        .query_row([who.user], |r| r.get(0))?;
    if !confirmed {
        problems.push(Problem::NoEmail);
    }
    problems.extend(model_problems(c, spending));
    Ok(problems)
}

/// The keys for which the list has no room.
fn more_keys(keys: &[KeyRow]) -> Option<MoreKeys> {
    let mut states = keys.iter().filter(|row| row.needs_me()).skip(PROBLEM_KEYS).map(|row| row.key.state);
    let first = states.next()?;
    let (count, is_same) = states.fold((1, true), |(count, is_same), state| (count + 1, is_same && state == first));
    Some(MoreKeys { count, state: is_same.then_some(first) })
}

/// Models of the last seven days that are paused, were switched off by their maker, or will be in a month.
fn model_problems(c: &Conn, spending: &Spending) -> Vec<Problem> {
    let (now, catalogue) = (c.now(), c.catalogue());
    let problem = |model: &Model| {
        let name = model.slug.clone();
        if let Some(stop) = catalogue.switch(&Target::Model(model.id), now) {
            return Some(Problem::ModelDown { model: name, since: stop.set_at, says: stop.public_text.clone() });
        }
        let at = model.retires_at.filter(|at| at.get() < now.get() + 30 * DAY)?;
        match (at > now, model.state) {
            (true, _) => Some(Problem::ModelRetires { model: name, at }),
            (false, ModelState::Off) => Some(Problem::ModelRetired { model: name, at }),
            (false, _) => None,
        }
    };
    let used = models_of(c, spending, pace::WEEK as usize);
    used.iter().filter_map(|used| problem(catalogue.model(&used.name)?)).collect()
}

/// What the frame of every page shows: the balance with its strip, stopped keys, the banner (50-web.md 0.7).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Frame {
    pub balance: Balance,
    /// Spending in the days of the floor by pattern, the largest first.
    pub strip: Vec<StripPart>,
    /// "N stopped" beside Keys.
    pub keys_stopped: usize,
    /// Not on the page of a new account.
    pub low: Option<Low>,
    /// Requests of everybody are paused since then.
    pub paused_since: Option<Ms>,
    pub paused_says: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct StripPart {
    pub tile: u32,
    pub amount_idr_micro: Micros,
}

/// The frame of a page.
pub fn frame(c: &Conn, who: &Customer) -> Result<Frame, StoreError> {
    let floor = floor::floor(c, who)?;
    let balance = facts::balance(c, who.user)?;
    let keys_stopped = facts::keys(c, who.user)?.iter().filter(|key| is_stopped(key.state)).count();
    let strip = floor
        .keys
        .iter()
        .map(|key| {
            let of_key = floor.days.iter().flat_map(|day| &day.spent).filter(|spend| spend.key_id == key.id);
            StripPart { tile: key.tile, amount_idr_micro: of_key.map(|spend| spend.amount_idr_micro).sum() }
        })
        .collect();
    let catalogue = c.catalogue();
    let pause = catalogue.switch(&Target::All, c.now());
    Ok(Frame {
        strip,
        keys_stopped,
        low: if floor.too_early && !had_credit(&floor) {
            None
        } else {
            low(c, &floor, &balance, short(c, who.user, &who.zone, &balance)?)
        },
        paused_since: pause.map(|p| p.set_at),
        paused_says: pause.and_then(|p| p.public_text.clone()),
        balance,
    })
}
