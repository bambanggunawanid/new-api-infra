use blance_accounts::Customer;
use blance_money::Micros;
use blance_shapes::KeyState;
use blance_store::{Conn, StoreError, facts};
use serde::Serialize;

use super::row::{KeyRow, load};

/// The order of the list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeyOrder {
    /// What needs somebody first: stopped, near its cap, working, not used, resting.
    #[default]
    Need,
    Newest,
}

/// What the address of the page asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyFilter {
    /// Part of a name, of the visible characters or of a model id.
    pub text: String,
    pub state: Option<KeyState>,
    pub order: KeyOrder,
    /// From 1.
    pub page: usize,
    pub per_page: usize,
}

impl Default for KeyFilter {
    fn default() -> Self {
        Self { text: String::new(), state: None, order: KeyOrder::Need, page: 1, per_page: 50 }
    }
}

/// How many keys there are in each state, whatever the filter is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct KeyCounts {
    pub all: usize,
    pub blocked: usize,
    /// Stopped at their cap.
    pub at_cap: usize,
    pub near_cap: usize,
    pub working: usize,
    pub unused: usize,
    pub expired: usize,
    pub paused: usize,
    /// Those that would work if there were credit.
    pub waiting: usize,
}

impl KeyCounts {
    pub(crate) fn of(rows: &[KeyRow]) -> Self {
        let mut counts = Self { all: rows.len(), ..Self::default() };
        for row in rows {
            counts.waiting += usize::from(row.waits);
            *match row.key.state {
                KeyState::Blocked => &mut counts.blocked,
                KeyState::AtCap => &mut counts.at_cap,
                KeyState::NearCap => &mut counts.near_cap,
                KeyState::Working => &mut counts.working,
                KeyState::Unused => &mut counts.unused,
                KeyState::Expired => &mut counts.expired,
                KeyState::Paused => &mut counts.paused,
            } += 1;
        }
        counts
    }

    /// The number beside "Keys" on every page (PAR-005).
    pub const fn stopped(&self) -> usize {
        self.at_cap + self.blocked
    }
}

/// A page of keys.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Keys {
    pub rows: Vec<KeyRow>,
    pub counts: KeyCounts,
    /// Keys that match the filter.
    pub found: usize,
    pub page: usize,
    pub pages: usize,
    /// What the keys may still spend together, without those that are paused, expired or stopped by us. When it is above
    /// the balance, requests stop at whichever runs out first (PAR-050).
    pub may_spend_idr_micro: Micros,
    pub balance_idr_micro: Micros,
    pub held_idr_micro: Micros,
}

/// The tiles that the keys of a customer have: the next new key gets another one.
pub fn tiles_in_use(c: &Conn, who: &Customer) -> Result<Vec<u32>, StoreError> {
    let sql = "SELECT tile FROM api_keys WHERE user_id = ?1 AND state <> 'deleted'";
    let mut statement = c.prepare_cached(sql)?;
    Ok(statement.query_map([who.user], |r| r.get(0))?.collect::<Result<_, _>>()?)
}

/// A page of the list of keys. A page past the end is the last one (PAR-073).
pub fn keys(c: &Conn, who: &Customer, filter: &KeyFilter) -> Result<Keys, StoreError> {
    let mut rows = load(c, who.user, &who.zone)?;
    let balance = facts::balance(c, who.user)?;
    let counts = KeyCounts::of(&rows);
    let may_spend =
        rows.iter().filter(|r| r.may_spend()).map(|r| r.key.left_idr_micro).fold(Micros::ZERO, Micros::saturating_add);
    let text = filter.text.trim().to_lowercase();
    rows.retain(|row| filter.state.is_none_or(|state| row.key.state == state) && row.matches(&text));
    if filter.order == KeyOrder::Need {
        rows.sort_by_cached_key(KeyRow::rank);
    }
    let per_page = filter.per_page.clamp(1, 1_000);
    let (found, pages) = (rows.len(), rows.len().div_ceil(per_page).max(1));
    let page = filter.page.clamp(1, pages);
    let rows = rows.into_iter().skip((page - 1) * per_page).take(per_page).collect();
    Ok(Keys {
        rows,
        counts,
        found,
        page,
        pages,
        may_spend_idr_micro: may_spend,
        balance_idr_micro: balance.balance_idr_micro,
        held_idr_micro: balance.held_idr_micro,
    })
}
