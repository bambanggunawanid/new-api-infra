//! Requests that were refused before they began, counted by cause (10-money.md 3.2): the table `refusals`.
//!
//! A refused request costs no write: it is counted in memory, and once a second the counts go into the table together.
//! A crash can lose the last second of them; they are not money.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::Mutex;

use blance_common::{Id, Key, KeyId, Ms, Req, UserId};
use blance_money::Micros;
use blance_shapes::{Code, Live};

use crate::lock::lock;
use crate::rows::stored;
use crate::store::Store;
use crate::{StoreError, Tx};

/// Different rows that one account can fill in one hour. What comes after counts under `other`.
const ROWS_PER_HOUR: i64 = 50;
/// Different rows in memory between two writes. Only an attack from very many accounts gets there.
const MOST: usize = 20_000;
const OTHER: &str = "other";
/// Characters that `refusals.model` has room for.
const LONGEST_MODEL: usize = 100;
const HOUR: i64 = 3_600_000;

/// A refused request. The facts are those of the newest one of its kind.
#[derive(Clone, Copy, Debug)]
pub struct Refused<'a> {
    pub user: UserId,
    pub key: KeyId,
    pub key_id: Id<Key>,
    pub code: Code,
    pub http_status: u16,
    /// As the customer wrote it. Only a name from the catalogue is stored.
    pub model: &'a str,
    pub request: Id<Req>,
    /// Input it brought.
    pub tokens: Option<u64>,
    /// Output it asked for.
    pub limit: Option<u64>,
    /// What it could have cost.
    pub needed: Option<Micros>,
    /// What was left.
    pub left: Option<Micros>,
}

/// Counts it, and tells whoever watches this account.
pub fn count(store: &Store, refused: &Refused<'_>) {
    let now = store.now();
    let is_known = store.catalogue().model(refused.model).is_some();
    let model = if is_known && refused.model.chars().count() <= LONGEST_MODEL { refused.model } else { "" };
    store.shared().refusals.add(refused, model, now);
    if store.live().is_wanted(refused.user) {
        store.live().emit(
            refused.user,
            Live::Refused {
                request_id: refused.request,
                key_id: refused.key_id,
                at: now,
                code: refused.code.as_str().to_owned(),
                model: model.to_owned(),
            },
        );
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Cause {
    user: UserId,
    hour: Ms,
    key: KeyId,
    /// `None`: the row for everything that has no room of its own.
    code: Option<Code>,
    model: String,
}

impl Cause {
    fn other(&self) -> Self {
        Self { user: self.user, hour: self.hour, key: KeyId(0), code: None, model: String::new() }
    }
}

#[derive(Clone, Debug)]
struct Count {
    count: i64,
    first_at: Ms,
    last_at: Ms,
    http_status: u16,
    request: Id<Req>,
    tokens: Option<i64>,
    limit: Option<i64>,
    needed: Option<Micros>,
    left: Option<Micros>,
}

impl Count {
    fn add(&mut self, newer: &Self) {
        let (count, first_at) = (self.count + newer.count, self.first_at.min(newer.first_at));
        *self = Self { count, first_at, ..newer.clone() };
    }
}

/// The counts since the last write.
#[derive(Debug, Default)]
pub(crate) struct Refusals(Mutex<Counts>);

/// Counts on their way into the table.
#[derive(Debug, Default)]
pub(crate) struct Counts(HashMap<Cause, Count>);

impl Refusals {
    fn add(&self, refused: &Refused<'_>, model: &str, now: Ms) {
        let cause = Cause {
            user: refused.user,
            hour: Ms::new(now.get() - now.get().rem_euclid(HOUR)),
            key: refused.key,
            code: Some(refused.code),
            model: model.to_owned(),
        };
        let count = Count {
            count: 1,
            first_at: now,
            last_at: now,
            http_status: refused.http_status,
            request: refused.request,
            tokens: refused.tokens.map(stored),
            limit: refused.limit.map(stored),
            needed: refused.needed,
            left: refused.left,
        };
        let mut counts = lock(&self.0);
        let cause = if counts.0.len() < MOST || counts.0.contains_key(&cause) { cause } else { cause.other() };
        if counts.0.len() < 2 * MOST || counts.0.contains_key(&cause) {
            counts.put(cause, count);
        }
    }

    /// Everything counted so far; counting goes on from zero. `None`: nothing was refused.
    pub fn take(&self) -> Option<Counts> {
        let counts = std::mem::take(&mut *lock(&self.0));
        (!counts.0.is_empty()).then_some(counts)
    }
}

impl Counts {
    fn put(&mut self, cause: Cause, count: Count) {
        match self.0.entry(cause) {
            Entry::Occupied(mut old) => old.get_mut().add(&count),
            Entry::Vacant(new) => {
                new.insert(count);
            }
        }
    }

    /// Adds the counts to the table. This is repeated until it works, so a row that the table does not take is left out:
    /// it would never work, and nobody's refusals would be counted any more.
    pub fn write(&self, tx: &Tx) -> Result<(), StoreError> {
        let mut rows = Rows::new();
        for (cause, count) in &self.0 {
            match tx.attempt(|tx| add(tx, &mut rows, cause, count))? {
                Err(error) if error.constraint().is_some() => {
                    tracing::error!(?cause, %error, "refused requests were not counted");
                }
                added => added?,
            }
        }
        Ok(())
    }
}

/// Different rows that an account has in an hour, `other` not counted.
type Rows = HashMap<(UserId, Ms), i64>;

fn add(tx: &Tx, rows: &mut Rows, cause: &Cause, count: &Count) -> Result<(), StoreError> {
    if update(tx, cause, count)? {
        return Ok(());
    }
    let used = match rows.entry((cause.user, cause.hour)) {
        Entry::Occupied(used) => used.into_mut(),
        Entry::Vacant(new) => new.insert(
            tx.prepare_cached("SELECT count(*) FROM refusals WHERE user_id = ?1 AND hour = ?2 AND code <> ?3")?
                .query_row((cause.user, cause.hour, OTHER), |r| r.get(0))?,
        ),
    };
    if cause.code.is_some() && *used < ROWS_PER_HOUR {
        insert(tx, cause, count)?;
        *used += 1;
        return Ok(());
    }
    let other = cause.other();
    if !update(tx, &other, count)? {
        insert(tx, &other, count)?;
    }
    Ok(())
}

/// `false`: there is no such row yet.
fn update(tx: &Tx, cause: &Cause, count: &Count) -> Result<bool, StoreError> {
    let changed = tx
        .prepare_cached(
            "UPDATE refusals SET count = count + ?6, last_at = max(last_at, ?7), http_status = ?8, last_request = ?9,
                    last_tokens = ?10, last_limit = ?11, last_needed = ?12, last_left = ?13
             WHERE user_id = ?1 AND hour = ?2 AND key_id = ?3 AND code = ?4 AND model = ?5",
        )?
        .execute((
            cause.user,
            cause.hour,
            cause.key,
            cause.code.map_or(OTHER, Code::as_str),
            &cause.model,
            count.count,
            count.last_at,
            count.http_status,
            count.request,
            count.tokens,
            count.limit,
            count.needed,
            count.left,
        ))?;
    Ok(changed > 0)
}

fn insert(tx: &Tx, cause: &Cause, count: &Count) -> Result<(), StoreError> {
    tx.prepare_cached(
        "INSERT INTO refusals (user_id, hour, key_id, code, model, count, first_at, last_at, http_status, last_request,
                               last_tokens, last_limit, last_needed, last_left)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
    )?
    .execute((
        cause.user,
        cause.hour,
        cause.key,
        cause.code.map_or(OTHER, Code::as_str),
        &cause.model,
        count.count,
        count.first_at,
        count.last_at,
        count.http_status,
        count.request,
        count.tokens,
        count.limit,
        count.needed,
        count.left,
    ))?;
    Ok(())
}
