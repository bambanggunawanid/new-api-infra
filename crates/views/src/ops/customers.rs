use blance_accounts::Operator;
use blance_common::{Ms, UserId};
use blance_money::Micros;
use blance_store::names::AccountState;
use blance_store::{Conn, StoreError, facts};
use rusqlite::params_from_iter;
use serde::Serialize;

use super::{find_customer, last_days};
use crate::Who;
use crate::keys::is_stopped;
use crate::sql::{Where, count, sum};

/// Which customers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CustomerView {
    #[default]
    All,
    /// They sent a request in the last seven days.
    Active,
    /// Less than Rp 1 is left.
    Empty,
    /// Stopped by an operator.
    OnHold,
}

/// In which order (PAR-133).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CustomerOrder {
    #[default]
    Newest,
    Balance,
    LastSignIn,
    /// Spending of the last 30 days.
    Spent,
}

/// What the address of the page asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomerFilter {
    /// The beginning of a user name, an id, or a complete e-mail address: addresses are sealed, so a part of one finds
    /// nothing.
    pub text: String,
    pub view: CustomerView,
    pub order: CustomerOrder,
    /// From 1.
    pub page: usize,
    pub per_page: usize,
}

impl Default for CustomerFilter {
    fn default() -> Self {
        Self { text: String::new(), view: CustomerView::All, order: CustomerOrder::Newest, page: 1, per_page: 50 }
    }
}

/// A customer in the list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CustomerRow {
    #[serde(flatten)]
    pub who: Who,
    pub display_name: String,
    pub state: AccountState,
    /// The owner's own account.
    pub internal: bool,
    pub keys: usize,
    pub keys_stopped: usize,
    pub balance_idr_micro: Micros,
    /// Of the last 30 days.
    pub spent_idr_micro: Micros,
    pub requests: u64,
    pub last_request_at: Option<Ms>,
    pub last_sign_in_at: Option<Ms>,
    pub joined_at: Ms,
}

/// A page of customers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Customers {
    pub rows: Vec<CustomerRow>,
    /// Customers in each view.
    pub all: usize,
    pub active: usize,
    pub empty: usize,
    pub on_hold: usize,
    /// Customers that match the filter.
    pub found: usize,
    pub page: usize,
    pub pages: usize,
}

/// A page of the list of customers.
///
/// Counting and sorting look at every customer, on purpose: there are thousands of them, not millions. Everything that
/// costs more is only read for the rows of the page.
pub fn customers(c: &Conn, _: &Operator, filter: &CustomerFilter) -> Result<Customers, StoreError> {
    let now = c.now();
    let week = last_days(now, 7).from;
    let sql = "SELECT count(*), sum(EXISTS (SELECT 1 FROM usage_hours WHERE user_id = u.id AND hour >= ?1)),
                      sum(w.balance < 1000000), sum(u.state = 'frozen')
               FROM users u CROSS JOIN wallets w ON w.user_id = u.id";
    let counts = c
        .prepare_cached(sql)?
        .query_row([week], |r| Ok([count(r, 0)?, count(r, 1)?, count(r, 2)?, count(r, 3)?]))?
        .map(|n| usize::try_from(n).unwrap_or(usize::MAX));

    let mut conditions = Where::default();
    let text = filter.text.trim().to_lowercase();
    let mut index = "";
    if !text.is_empty() {
        if let Some(user) = find_customer(c, filter.text.trim())? {
            conditions.and("u.id = ?", user);
        } else {
            // Names have only small letters, digits and signs before 'z', so this is the end of all that begin like this.
            conditions.and("u.username >= ?", text.as_str()).and("u.username < ?", format!("{text}\u{ffff}").as_str());
            index = "INDEXED BY sqlite_autoindex_users_2";
        }
    }
    match filter.view {
        CustomerView::All => {}
        CustomerView::Active => {
            conditions.and("EXISTS (SELECT 1 FROM usage_hours WHERE user_id = u.id AND hour >= ?)", week);
        }
        CustomerView::Empty => {
            conditions.fixed("w.balance < 1000000");
        }
        CustomerView::OnHold => {
            conditions.fixed("u.state = 'frozen'");
        }
    }
    let month = last_days(now, 30).from.get();
    let weight = match filter.order {
        CustomerOrder::Newest => "u.created_at".to_owned(),
        CustomerOrder::Balance => "w.balance".to_owned(),
        CustomerOrder::LastSignIn => "coalesce(u.last_sign_in_at, 0)".to_owned(),
        CustomerOrder::Spent => {
            "coalesce((SELECT sum(cost) FROM usage_hours WHERE user_id = u.id AND hour >= ?), 0)".to_owned()
        }
    };
    let mut values = Vec::new();
    if filter.order == CustomerOrder::Spent {
        values.push(rusqlite::types::Value::Integer(month));
    }
    values.extend(conditions.values().iter().cloned());
    let sql = format!(
        "SELECT u.id, {weight} FROM users u {index} CROSS JOIN wallets w ON w.user_id = u.id {} ORDER BY 2 DESC, 1 DESC",
        conditions.text()
    );
    let mut statement = c.prepare_cached(&sql)?;
    let short: Vec<UserId> = statement.query_map(params_from_iter(values), |r| r.get(0))?.collect::<Result<_, _>>()?;

    let per_page = filter.per_page.clamp(1, 200);
    let pages = short.len().div_ceil(per_page).max(1);
    let page = filter.page.clamp(1, pages);
    let rows =
        short.iter().skip((page - 1) * per_page).take(per_page).map(|user| row(c, *user)).collect::<Result<_, _>>()?;
    let [all, active, empty, on_hold] = counts;
    Ok(Customers { rows, all, active, empty, on_hold, found: short.len(), page, pages })
}

fn row(c: &Conn, user: UserId) -> Result<CustomerRow, StoreError> {
    let month = last_days(c.now(), 30).from;
    let keys = facts::keys(c, user)?;
    let (spent, requests) = c
        .prepare_cached("SELECT sum(cost), sum(requests) FROM usage_hours WHERE user_id = ?1 AND hour >= ?2")?
        .query_row((user, month), |r| Ok((sum(r, 0)?, count(r, 1)?)))?;
    let sql = "SELECT u.public_id, u.username, u.display_name, u.state, u.internal, w.balance, u.last_sign_in_at,
                      u.created_at, (SELECT max(started_at) FROM requests WHERE user_id = u.id)
               FROM users u JOIN wallets w ON w.user_id = u.id WHERE u.id = ?1";
    Ok(c.prepare_cached(sql)?.query_row([user], |r| {
        Ok(CustomerRow {
            who: Who { id: r.get(0)?, name: r.get(1)? },
            display_name: r.get(2)?,
            state: r.get(3)?,
            internal: r.get(4)?,
            keys: keys.len(),
            keys_stopped: keys.iter().filter(|key| is_stopped(key.state)).count(),
            balance_idr_micro: r.get(5)?,
            spent_idr_micro: spent,
            requests,
            last_request_at: r.get(8)?,
            last_sign_in_at: r.get(6)?,
            joined_at: r.get(7)?,
        })
    })?)
}
