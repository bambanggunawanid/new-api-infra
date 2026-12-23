//! The statement: every change of the balance, with the balance after it (PAR-091, 092).

use blance_accounts::Customer;
use blance_common::{Id, Key, KeyId, Ms, OrderId, UserId, Zone};
use blance_money::Micros;
use blance_store::names::LedgerKind;
use blance_store::{Conn, StoreError, facts};
use serde::Serialize;

use crate::Period;
use crate::days::{Days, Span, date};
use crate::floor::spent_between;
use crate::names::Names;
use crate::pace::Spending;
use crate::requests::first_of_account;

/// A period of the account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Statement {
    pub span: Span,
    pub opening_idr_micro: Micros,
    /// Oldest first. The spending of a day is one line, after what was credited on it.
    pub lines: Vec<StatementLine>,
    /// The balance at the end: what the last line says. Held credit is still in it.
    pub closing_idr_micro: Micros,
    pub came_in_idr_micro: Micros,
    pub taken_idr_micro: Micros,
    pub spent_idr_micro: Micros,
    pub requests: u64,
    /// The largest spending of a day, for the scale of the tiles.
    pub largest_idr_micro: Micros,
}

/// One line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StatementLine {
    /// The day, `2026-12-23`.
    pub date: String,
    /// The moment of a credit; for the spending of a day its beginning.
    pub at: Ms,
    pub what: Change,
    /// Below zero for what was spent or taken.
    pub amount_idr_micro: Micros,
    pub balance_idr_micro: Micros,
    /// The payment behind it.
    pub order_id: Option<OrderId>,
    /// `QRIS2`, `BCAVA` …: how it was paid.
    pub channel: Option<String>,
    /// Who spent it, the largest first.
    pub parts: Vec<KeyPart>,
    pub requests: u64,
}

/// What changed the balance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    /// Requests of a day.
    Spent,
    Topup,
    Code,
    Welcome,
    Add,
    Take,
    Reversal,
    Import,
}

impl From<LedgerKind> for Change {
    fn from(kind: LedgerKind) -> Self {
        match kind {
            LedgerKind::Topup => Self::Topup,
            LedgerKind::Code => Self::Code,
            LedgerKind::Welcome => Self::Welcome,
            LedgerKind::Add => Self::Add,
            LedgerKind::Take => Self::Take,
            LedgerKind::Reversal => Self::Reversal,
            LedgerKind::Import => Self::Import,
        }
    }
}

/// The spending of one key on a day.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct KeyPart {
    pub key_id: Id<Key>,
    pub name: String,
    pub tile: u32,
    pub amount_idr_micro: Micros,
}

/// The statement of a period. Ledger and hourly totals are kept for good, so any period can be asked for.
pub fn statement(c: &Conn, who: &Customer, period: Period) -> Result<Statement, StoreError> {
    let span = period.span(&who.zone, c.now(), first_of_account(c, who)?);
    of_user(c, who.user, &who.zone, span)
}

pub(crate) fn of_user(c: &Conn, user: UserId, zone: &Zone, span: Span) -> Result<Statement, StoreError> {
    let days = Days::new(zone, span);
    let spending = Spending::read(c, user, None, &days, span)?;

    // Backwards from now: the balance is what is certain.
    let balance = facts::balance(c, user)?.balance_idr_micro;
    let credited: Micros = c
        .prepare_cached("SELECT coalesce(sum(amount), 0) FROM ledger WHERE user_id = ?1 AND at >= ?2")?
        .query_row((user, span.from), |r| r.get(0))?;
    let spent = spending.by_key.values().flatten().copied().sum::<Micros>();
    let later = spent_between(c, user, span.to, Ms::new(i64::MAX))?;
    let opening = balance - credited + spent + later;

    let names = Names::read(c, user, spending.by_key.keys().copied())?;
    let mut entries = entries(c, user, span)?.into_iter().peekable();
    let mut statement = Statement {
        span,
        opening_idr_micro: opening,
        lines: Vec::new(),
        closing_idr_micro: opening,
        came_in_idr_micro: Micros::ZERO,
        taken_idr_micro: Micros::ZERO,
        spent_idr_micro: Micros::ZERO,
        requests: 0,
        largest_idr_micro: Micros::ZERO,
    };
    for (n, (start, requests)) in days.starts().iter().zip(&spending.requests).enumerate() {
        let next = days.starts().get(n + 1).copied().unwrap_or(span.to);
        while let Some(mut line) = entries.next_if(|line| line.at < next) {
            line.date = date(zone, line.at);
            statement.add(line);
        }
        if *requests > 0 {
            let parts = parts(&names, &spending, n);
            let spent = parts.iter().map(|part| part.amount_idr_micro).sum::<Micros>();
            statement.requests += requests;
            statement.largest_idr_micro = statement.largest_idr_micro.max(spent);
            statement.add(StatementLine {
                date: date(zone, *start),
                at: *start,
                what: Change::Spent,
                amount_idr_micro: Micros::ZERO - spent,
                balance_idr_micro: Micros::ZERO,
                order_id: None,
                channel: None,
                parts,
                requests: *requests,
            });
        }
    }
    Ok(statement)
}

impl Statement {
    fn add(&mut self, mut line: StatementLine) {
        let amount = line.amount_idr_micro;
        self.closing_idr_micro += amount;
        line.balance_idr_micro = self.closing_idr_micro;
        match line.what {
            Change::Spent => self.spent_idr_micro -= amount,
            _ if amount.is_negative() => self.taken_idr_micro -= amount,
            _ => self.came_in_idr_micro += amount,
        }
        self.lines.push(line);
    }
}

/// Rows of the ledger, the oldest first, without date and balance.
fn entries(c: &Conn, user: UserId, span: Span) -> Result<Vec<StatementLine>, StoreError> {
    let mut statement = c.prepare_cached(
        "SELECT l.at, l.kind, l.amount, o.id, o.channel
         FROM ledger l LEFT JOIN orders o ON l.kind IN ('topup', 'reversal') AND o.id = substr(l.ref, 1, 18)
         WHERE l.user_id = ?1 AND l.at >= ?2 AND l.at < ?3 ORDER BY l.at, l.id",
    )?;
    let lines = statement
        .query_map((user, span.from, span.to), |r| {
            Ok(StatementLine {
                date: String::new(),
                at: r.get(0)?,
                what: r.get::<_, LedgerKind>(1)?.into(),
                amount_idr_micro: r.get(2)?,
                balance_idr_micro: Micros::ZERO,
                order_id: r.get(3)?,
                channel: r.get(4)?,
                parts: Vec::new(),
                requests: 0,
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(lines)
}

fn parts(names: &Names, spending: &Spending, day: usize) -> Vec<KeyPart> {
    let part = |(key, days): (&KeyId, &Vec<Micros>)| {
        let amount = days.get(day).copied().filter(|a| a.is_positive())?;
        let key = names.of(*key)?;
        Some(KeyPart { key_id: key.id, name: key.name.clone(), tile: key.tile, amount_idr_micro: amount })
    };
    let mut parts: Vec<KeyPart> = spending.by_key.iter().filter_map(part).collect();
    parts.sort_by_key(|part| (std::cmp::Reverse(part.amount_idr_micro), part.key_id));
    parts
}
