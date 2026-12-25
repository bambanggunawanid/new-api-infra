use std::fmt;
use std::sync::LazyLock;

use blance_common::Ms;
use rusqlite::Connection;

use crate::facts::BROUGHT_NOTHING;
use crate::rows::stored;
use crate::{Conn, StoreError, settings};

/// A sum that does not hold: the first thing an operator must hear about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Violation {
    /// `INV-1` … `INV-8`, as in 10-money.md 3.5.
    pub rule: &'static str,
    /// What is wrong, with the public id of the customer, key, request or order.
    pub what: String,
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.rule, self.what)
    }
}

/// Lines that one question may give.
const MOST: usize = 20;
/// A request lives at most 60 minutes, and its settlement comes right after it.
const OLDEST_HOLD_MINUTES: i64 = 75;

/// Each question gives one line of text for every violation. `?1` is the moment before which requests are only kept as
/// hourly totals, `?2` the moment before which no hold may have been made, `?3` the most lines.
const RULES: &[(&str, &str)] = &[
    (
        "INV-1",
        "SELECT u.public_id || ' has a balance of ' || w.balance || ' and holds ' || w.held || ', its requests hold ' ||
                coalesce(h.amount, 0)
         FROM wallets w JOIN users u ON u.id = w.user_id
              LEFT JOIN (SELECT user_id, sum(amount) AS amount FROM holds GROUP BY user_id) h ON h.user_id = w.user_id
         WHERE w.balance < 0 OR w.held < 0 OR w.held > w.balance OR w.held <> coalesce(h.amount, 0) LIMIT ?3",
    ),
    ("INV-1", "SELECT u.public_id || ' has no wallet' FROM users u WHERE NOT EXISTS (SELECT 1 FROM wallets WHERE user_id = u.id) LIMIT ?3"),
    (
        "INV-2",
        "SELECT k.public_id || ' holds ' || k.held || ', its requests hold ' || coalesce(h.amount, 0)
         FROM api_keys k LEFT JOIN (SELECT key_id, sum(amount) AS amount FROM holds GROUP BY key_id) h ON h.key_id = k.id
         WHERE k.held <> coalesce(h.amount, 0) LIMIT ?3",
    ),
    (
        "INV-3",
        "SELECT u.public_id || ' has a balance of ' || w.balance || ', credit less cost is ' ||
                (coalesce(l.amount, 0) - coalesce(c.cost, 0))
         FROM wallets w JOIN users u ON u.id = w.user_id
              LEFT JOIN (SELECT user_id, sum(amount) AS amount FROM ledger GROUP BY user_id) l ON l.user_id = w.user_id
              LEFT JOIN (SELECT user_id, sum(cost) AS cost FROM usage_hours GROUP BY user_id) c ON c.user_id = w.user_id
         WHERE w.balance <> coalesce(l.amount, 0) - coalesce(c.cost, 0) LIMIT ?3",
    ),
    (
        "INV-3",
        "SELECT u.public_id || ' has the ledger row ' || l.id || ' with ' || l.balance_after || ' after it, but ' || l.sum ||
                ' was credited by then'
         FROM (SELECT id, user_id, balance_after, sum(amount) OVER (PARTITION BY user_id ORDER BY id) AS sum FROM ledger) l
              JOIN users u ON u.id = l.user_id
         WHERE l.balance_after > l.sum LIMIT ?3",
    ),
    ("INV-4", "SELECT public_id || ' cost ' || cost || ' and held ' || hold_last FROM requests WHERE cost > hold_last LIMIT ?3"),
    (
        "INV-5",
        "SELECT r.public_id || ' is ' || r.state || ' and still holds ' || h.amount
         FROM holds h JOIN requests r ON r.id = h.request_id WHERE r.state <> 'running' LIMIT ?3",
    ),
    (
        "INV-5",
        "SELECT r.public_id || ' is running and holds nothing' FROM requests r
         WHERE r.state = 'running' AND NOT EXISTS (SELECT 1 FROM holds WHERE request_id = r.id) LIMIT ?3",
    ),
    (
        "INV-6",
        "SELECT o.id || ' was credited with ' || o.credited || ', the ledger says ' || coalesce(l.amount, 0)
         FROM orders o LEFT JOIN ledger l ON l.kind = 'topup' AND l.ref = o.id
         WHERE o.credited <> coalesce(l.amount, 0) OR l.user_id <> o.user_id LIMIT ?3",
    ),
    (
        "INV-6",
        "SELECT 'the ledger has credit for ' || l.ref || ', which is not a payment' FROM ledger l
         WHERE l.kind = 'topup' AND NOT EXISTS (SELECT 1 FROM orders WHERE id = l.ref) LIMIT ?3",
    ),
    (
        "INV-6",
        "SELECT o.id || ' had ' || o.taken_back || ' taken back, the ledger says ' || coalesce(l.amount, 0)
         FROM orders o LEFT JOIN (SELECT substr(ref, 1, instr(ref, '/') - 1) AS id, -sum(amount) AS amount FROM ledger
                                  WHERE kind = 'reversal' GROUP BY 1) l ON l.id = o.id
         WHERE o.taken_back <> coalesce(l.amount, 0) LIMIT ?3",
    ),
    (
        "INV-6",
        "SELECT 'the ledger takes back ' || l.ref || ', which is not a payment of this customer' FROM ledger l
         WHERE l.kind = 'reversal' AND NOT EXISTS
               (SELECT 1 FROM orders o WHERE o.id = substr(l.ref, 1, instr(l.ref, '/') - 1) AND o.user_id = l.user_id) LIMIT ?3",
    ),
    (
        "INV-6",
        "SELECT 'the used code …' || c.shown_last4 || ' has no credit' FROM topup_codes c
         WHERE c.state = 'used' AND NOT EXISTS
               (SELECT 1 FROM ledger l WHERE l.kind = 'code' AND l.ref = 'code:' || lower(hex(substr(c.code_hash, 1, 16)))
                                            AND l.user_id = c.used_by AND l.amount = c.amount) LIMIT ?3",
    ),
    (
        "INV-7",
        // A period ends too: a request from a time when the clock was ahead lies behind it. The ends are those of
        // `period::end`: midnight in Jakarta, seven hours before that of UTC, Monday, the 1st.
        // A key that nobody has used since details were deleted: its period began before that, so the hourly totals say it.
        "SELECT id || ' has spent ' || spent || ', its requests cost ' || cost
         FROM (SELECT k.public_id AS id, k.spent,
                      CASE WHEN k.period_start >= ?1
                      THEN (SELECT coalesce(sum(cost), 0) FROM requests
                            WHERE key_id = k.id AND started_at >= k.period_start AND started_at < k.ends)
                      ELSE (SELECT coalesce(sum(cost), 0) FROM usage_hours
                            WHERE user_id = k.user_id AND key_id = k.id AND hour >= k.period_start - k.period_start % 3600000
                                  AND hour < k.ends)
                      END AS cost
               FROM (SELECT *, CASE cap_period
                               WHEN 'day' THEN (day + 1) * 86400000
                               WHEN 'week' THEN (day - (day + 3) % 7 + 7) * 86400000
                               ELSE unixepoch(day * 86400, 'unixepoch', 'start of month', '+1 month') * 1000
                               END - 25200000 AS ends
                     FROM (SELECT *, (period_start + 25200000) / 86400000 AS day FROM api_keys WHERE cap_period <> 'total')) k)
         WHERE spent <> cost LIMIT ?3",
    ),
    (
        "INV-7",
        "SELECT public_id || ' has spent ' || spent || ', and ' || spent_ever || ' ever' FROM api_keys
         WHERE (cap_period = 'total' AND spent <> spent_ever) OR spent > spent_ever LIMIT ?3",
    ),
    (
        "INV-8",
        "SELECT r.public_id || ' has held ' || h.amount || ' for more than 75 minutes'
         FROM holds h JOIN requests r ON r.id = h.request_id WHERE h.created_at < ?2 LIMIT ?3",
    ),
];

/// Whether the totals of one hour agree with its requests. `?1` is the hour, `?2` the next one, `?3` the most lines.
///
/// One question for each hour: a question for all of them would sort every request there is, and its memory would grow
/// with the number of requests.
static HOUR: LazyLock<String> = LazyLock::new(|| {
    format!(
        "WITH details AS (
         SELECT user_id, key_id, model_id, provider_id, count(*) AS requests, sum({BROUGHT_NOTHING}) AS failed,
                sum(tokens_plain + tokens_write_5m + tokens_write_1h + tokens_read) AS tokens_in,
                sum(tokens_read) AS tokens_read, sum(tokens_out) AS tokens_out, sum(cost) AS cost,
                sum(provider_cost) AS provider_cost, sum(absorbed) AS absorbed
         FROM requests r WHERE state <> 'running' AND started_at >= ?1 AND started_at < ?2 GROUP BY 1, 2, 3, 4),
     totals AS (SELECT * FROM usage_hours WHERE hour = ?1)
     SELECT 'the totals of ' || (SELECT public_id FROM users WHERE id = coalesce(t.user_id, d.user_id)) ||
            ' for the hour ' || ?1 || ' differ from its requests'
     FROM totals t FULL JOIN details d
          ON d.user_id = t.user_id AND d.key_id = t.key_id AND d.model_id = t.model_id AND d.provider_id = t.provider_id
     WHERE (t.requests, t.failed, t.tokens_in, t.tokens_read, t.tokens_out, t.cost, t.provider_cost, t.absorbed)
           IS NOT (d.requests, d.failed, d.tokens_in, d.tokens_read, d.tokens_out, d.cost, d.provider_cost, d.absorbed)
     LIMIT ?3"
    )
});

/// The first time from `?1` on at which there is a request or an hourly total.
const NEXT: &str = "SELECT min(at) FROM (SELECT min(started_at) AS at FROM requests WHERE started_at >= ?1
                                         UNION ALL SELECT min(hour) FROM usage_hours WHERE hour >= ?1)";

/// INV-3 for every hour whose requests are still there.
fn hours(c: &Connection, from: Ms) -> Result<Vec<String>, StoreError> {
    let (mut next, mut hour) = (c.prepare_cached(NEXT)?, c.prepare_cached(&HOUR)?);
    let (mut lines, mut from) = (Vec::new(), from.get());
    while lines.len() < MOST {
        let Some(at) = next.query_row([from], |r| r.get::<_, Option<i64>>(0))? else { break };
        let begins = at - at.rem_euclid(super::settle::HOUR);
        from = begins + super::settle::HOUR;
        for line in hour.query_map((begins, from, stored(MOST - lines.len())), |r| r.get(0))? {
            lines.push(line?);
        }
    }
    Ok(lines)
}

/// Asks for every invariant of 3.5. A read closure sees one moment of the database, so running requests cannot make a sum
/// look wrong. An empty list is the good answer.
pub fn check(c: &Conn) -> Result<Vec<Violation>, StoreError> {
    check_at(c, c.now())
}

/// The same for any open file, for example a copy.
pub(crate) fn check_at(c: &Connection, now: Ms) -> Result<Vec<Violation>, StoreError> {
    let from = settings::requests_from(c)?;
    let oldest = Ms::new(now.get().saturating_sub(OLDEST_HOLD_MINUTES * 60_000));
    let mut violations = Vec::new();
    for (rule, sql) in RULES {
        let mut statement = c.prepare_cached(sql)?;
        // SQLite numbers the parameters up to the highest one that a question mentions; all of them mention `?3`.
        let lines = statement.query_map((from, oldest, stored(MOST)), |r| r.get::<_, String>(0))?;
        for what in lines {
            violations.push(Violation { rule, what: what? });
        }
    }
    violations.extend(hours(c, from)?.into_iter().map(|what| Violation { rule: "INV-3", what }));
    violations.sort_by_key(|violation| violation.rule);
    Ok(violations)
}
