use std::cmp::Reverse;
use std::collections::HashMap;

use blance_accounts::TokenKind;
use blance_common::{KeyId, Ms, UserId, Zone};
use blance_money::Micros;
use blance_shapes::{CapPeriod, Code, Key, KeyState};
use blance_store::{Conn, StoreError, facts};
use serde::Serialize;

use super::story::Refusals;
use crate::days::hour_of;
use crate::pace::{self, Raise, Spending, ToRaise};
use crate::short::short;
use crate::sql::count;

/// A key with what the list says about it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct KeyRow {
    #[serde(flatten)]
    pub key: Key,
    /// What it spends a day, over seven days. Zero while it is stopped, paused or expired.
    pub pace_idr_micro: Micros,
    /// The first moment of the day on which it reaches its cap at that pace. `None`: later than in thirty days, its
    /// period starts again before, it does not work, or it is too early to say.
    pub reaches_on: Option<Ms>,
    /// Its last day comes before it reaches its cap at that pace.
    pub ends_first: bool,
    /// It would take requests, but there is no credit for them.
    pub waits: bool,
    /// Its first spending is less than two days old, or there was none: no forecast yet.
    pub too_early: bool,
    /// Requests that run now.
    pub running: u32,
    /// Since when it is stopped, paused or expired. `None` at its cap: no request reached it, the cap was set below what
    /// the key had spent.
    pub stopped_at: Option<Ms>,
    /// Requests refused for the cap since then, at least: see [`Refusals`].
    pub refused: u64,
    #[serde(skip)]
    pub(crate) row: KeyId,
    /// Spending on each of the last seven days.
    #[serde(skip)]
    pub(crate) week: Vec<Micros>,
    /// The credit of the account.
    #[serde(skip)]
    pub(crate) balance: Micros,
}

impl KeyRow {
    /// Whether somebody has to do something about it.
    pub fn needs_me(&self) -> bool {
        matches!(self.key.state, KeyState::Blocked | KeyState::AtCap | KeyState::NearCap)
    }

    /// Whether it takes requests.
    pub fn works(&self) -> bool {
        matches!(self.key.state, KeyState::NearCap | KeyState::Working | KeyState::Unused)
    }

    /// Whether what is left of its cap can still be used. At its cap a small request may fit where a large one did not.
    pub(super) fn may_spend(&self) -> bool {
        self.works() || self.key.state == KeyState::AtCap
    }

    /// Amounts to raise its cap by.
    pub fn raises(&self) -> Vec<Raise> {
        // A week says nothing about a key that stopped in it, or that began in it.
        let is_part = self.key.state == KeyState::AtCap || self.too_early;
        let pace = if is_part { pace::while_working(&self.week) } else { self.pace_idr_micro };
        pace::raises(&ToRaise {
            cap: self.key.cap_idr_micro,
            spent: self.key.spent_idr_micro,
            held: self.key.held_idr_micro,
            pace,
            restarts: self.key.cap_period != CapPeriod::Total,
            too_early: self.too_early,
            balance: self.balance,
        })
    }

    /// Place in the list: what needs somebody first, then what works, then what rests.
    pub(crate) fn rank(&self) -> (u8, Reverse<i64>, Reverse<Option<Ms>>, Reverse<Ms>) {
        let (rank, weight) = match self.key.state {
            KeyState::Blocked => (0, 0),
            KeyState::AtCap => (1, self.stopped_at.map_or(0, Ms::get)),
            KeyState::NearCap => (2, self.share()),
            // Its requests are refused, like those of a stopped one.
            KeyState::Expired => (3, 0),
            KeyState::Working if self.pace_idr_micro.is_positive() => (4, self.pace_idr_micro.get()),
            KeyState::Unused => (5, 0),
            KeyState::Working => (6, 0),
            KeyState::Paused => (7, 0),
        };
        (rank, Reverse(weight), Reverse(self.key.last_used_at), Reverse(self.key.created_at))
    }

    /// How much of the cap is spent, in ten-thousandths.
    fn share(&self) -> i64 {
        let whole = i128::from(self.key.cap_idr_micro.get().max(1));
        i64::try_from(i128::from(self.key.spent_idr_micro.get()) * 10_000 / whole).unwrap_or(i64::MAX)
    }

    /// Whether its name, its visible characters or its models contain this text, in small letters. A whole key is found by the characters
    /// that everybody can see; the rest of it is not looked at.
    pub(super) fn matches(&self, text: &str) -> bool {
        let is_key =
            text.len() > 24 && text.starts_with(TokenKind::ApiKey.prefix()) && !text.contains(char::is_whitespace);
        if let (true, Some(start)) = (is_key, text.get(..self.key.prefix.len())) {
            return start.eq_ignore_ascii_case(&self.key.prefix) && text.ends_with(&self.key.last4.to_lowercase());
        }
        let has = |place: &str| place.to_lowercase().contains(text);
        has(&self.key.name)
            || has(&self.key.prefix)
            || has(&self.key.last4)
            || self.key.models.iter().flatten().any(|model| has(model))
    }
}

/// Every key of a customer that is not deleted, the newest first.
pub(crate) fn load(c: &Conn, user: UserId, zone: &Zone) -> Result<Vec<KeyRow>, StoreError> {
    load_with(c, user, zone, &Spending::week(c, user, None, zone)?)
}

/// [`load`] when the spending of at least the last seven days is known already.
pub(crate) fn load_with(c: &Conn, user: UserId, zone: &Zone, spending: &Spending) -> Result<Vec<KeyRow>, StoreError> {
    rows(c, user, zone, None, facts::keys(c, user)?, spending)
}

/// One key of a customer that is not deleted, without looking at the others.
pub(crate) fn load_one(c: &Conn, user: UserId, zone: &Zone, key: KeyId) -> Result<KeyRow, StoreError> {
    let spending = Spending::week(c, user, Some(key), zone)?;
    let found = rows(c, user, zone, Some(key), vec![facts::key(c, key)?], &spending)?.pop();
    found.ok_or(StoreError::NotFound("the key"))
}

fn rows(
    c: &Conn,
    user: UserId,
    zone: &Zone,
    only: Option<KeyId>,
    keys: Vec<Key>,
    spending: &Spending,
) -> Result<Vec<KeyRow>, StoreError> {
    let now = c.now();
    // The same rows in the same order: both queries belong to one moment. The time in `near_told_at` is that of the
    // settlement which reached the cap, and it goes when the cap is changed.
    let more: Vec<(KeyId, Option<Ms>, Option<Ms>, bool)> = c
        .prepare_cached(
            "SELECT id, coalesce(stopped_at, near_told_at), state_at,
                    (SELECT 1 FROM requests r INDEXED BY requests_key_time
                     WHERE r.key_id = k.id AND r.started_at <= ?2 AND r.cost > 0
                     ORDER BY r.started_at DESC LIMIT 1) IS NULL
             FROM api_keys k WHERE user_id = ?1 AND state <> 'deleted' AND (?3 IS NULL OR id = ?3) ORDER BY id DESC",
        )?
        .query_map((user, pace::two_days_ago(now), only), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<Result<_, _>>()?;
    let running = running(c, user)?;
    let balance = facts::balance(c, user)?;
    let has_credit = short(c, user, zone, &balance)?.is_none_or(|short| !short.refuses_all);
    let row = |(key, (row, stopped_at, state_at, too_early)): (Key, (KeyId, _, _, bool))| {
        let mut row = KeyRow {
            pace_idr_micro: Micros::ZERO,
            reaches_on: None,
            ends_first: false,
            waits: false,
            too_early,
            running: running.get(&row).copied().unwrap_or(0),
            stopped_at: match key.state {
                KeyState::Blocked | KeyState::Paused => state_at,
                KeyState::Expired => key.expires_at,
                KeyState::AtCap => stopped_at,
                KeyState::NearCap | KeyState::Working | KeyState::Unused => None,
            },
            refused: 0,
            row,
            week: spending.week_of(row).to_vec(),
            balance: balance.balance_idr_micro,
            key,
        };
        if row.works() {
            row.pace_idr_micro = pace::per_day(pace::total(&row.week));
            let reaches = pace::runs_out(zone, now, row.key.left_idr_micro, row.pace_idr_micro);
            row.reaches_on = reaches.filter(|at| !too_early && row.key.period_ends_at.is_none_or(|end| *at < end));
            row.waits = !has_credit;
            if row.waits {
                // Nothing can be spent until there is credit.
                row.reaches_on = None;
            } else if row.reaches_on.zip(row.key.expires_at).is_some_and(|(cap, end)| end <= cap) {
                (row.reaches_on, row.ends_first) = (None, true);
            }
        }
        row
    };
    let mut rows: Vec<KeyRow> = keys.into_iter().zip(more).map(row).collect();
    count_refused(c, user, &mut rows)?;
    Ok(rows)
}

fn running(c: &Conn, user: UserId) -> Result<HashMap<KeyId, u32>, StoreError> {
    let mut statement = c.prepare_cached("SELECT key_id, count(*) FROM holds WHERE user_id = ?1 GROUP BY key_id")?;
    let counts = statement.query_map([user], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
    Ok(counts)
}

/// How many requests the stopped keys have refused since they stopped. One query for all of them.
fn count_refused(c: &Conn, user: UserId, rows: &mut [KeyRow]) -> Result<(), StoreError> {
    let mut stopped: HashMap<KeyId, &mut KeyRow> = rows
        .iter_mut()
        .filter(|row| row.key.state == KeyState::AtCap && row.stopped_at.is_some())
        .map(|row| (row.row, row))
        .collect();
    let Some(first) = stopped.values().filter_map(|row| row.stopped_at).min() else { return Ok(()) };
    let mut statement = c.prepare_cached(
        "SELECT key_id, first_at, last_at, count FROM refusals WHERE user_id = ?1 AND hour >= ?2 AND code = ?3",
    )?;
    let mut found = statement.query((user, hour_of(first), Code::KeyCap.as_str()))?;
    while let Some(refused) = found.next()? {
        let Some(row) = stopped.get_mut(&refused.get(0)?) else { continue };
        let group = Refusals { first_at: refused.get(1)?, at: refused.get(2)?, times: count(refused, 3)? };
        row.refused += row.stopped_at.and_then(|stop| group.since(stop)).map_or(0, |group| group.times);
    }
    Ok(())
}
