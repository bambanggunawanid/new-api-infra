use blance_common::{KeyId, Ms, UserId, Zone};
use blance_money::Micros;
use blance_shapes::Code;
use blance_store::{Conn, StoreError};
use serde::Serialize;

use super::KeyRow;
use crate::days::{HOUR, Span, hour_of};
use crate::sql::count;

/// "What stopped it": how the spending of a key climbed to its cap, and what was refused afterwards.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Story {
    pub cap_idr_micro: Micros,
    /// The line begins here: with the period of the cap, at most seven days before the stop.
    pub from: Ms,
    pub to: Ms,
    /// Each full hour with spending, and the sum at its end. The first step is the sum at `from`.
    pub steps: Vec<Step>,
    pub stopped_at: Ms,
    /// Refused for the cap after the stop, by hour.
    pub refused: Vec<Refusals>,
    pub refused_count: u64,
    /// Requests that the line stands for.
    pub requests: u64,
    /// The model that cost most, and how much of the spending it made, in percent.
    pub model: Option<String>,
    pub model_percent: u8,
    /// The dearest of them, of the last thousand.
    pub largest_idr_micro: Micros,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Step {
    pub at: Ms,
    pub spent_idr_micro: Micros,
}

/// Refused requests of one hour. They are counted by the hour, so in the hour of a stop only the newest one is certain to
/// lie after it, when others came before: then it counts alone, and every number is "at least".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Refusals {
    pub first_at: Ms,
    pub at: Ms,
    pub times: u64,
}

impl Refusals {
    /// The refusal that stops a key is counted with the time at which it was asked, a little before.
    const EARLY: i64 = 60_000;

    /// What of these came after a stop.
    pub(super) fn since(self, stop: Ms) -> Option<Self> {
        let from = Ms::new(stop.get() - Self::EARLY);
        if self.first_at >= from {
            Some(self)
        } else if self.at >= from {
            Some(Self { first_at: self.at, at: self.at, times: 1 })
        } else {
            None
        }
    }
}

/// Longest line before the stop.
const DAYS: i32 = 7;

/// Tells the story of a key that is stopped at its cap. `None`: it is not, or no request stopped it.
pub(crate) fn story(c: &Conn, user: UserId, zone: &Zone, row: &KeyRow) -> Result<Option<Story>, StoreError> {
    let (blance_shapes::KeyState::AtCap, Some(stopped_at)) = (row.key.state, row.stopped_at) else {
        return Ok(None);
    };
    let period = hour_of(row.key.period_started_at);
    let from = zone.day_start_plus(stopped_at, 1 - DAYS).max(period);
    let to = Ms::new(hour_of(c.now()).get() + HOUR);
    let line = Span { from, to: Ms::new(hour_of(stopped_at).get() + HOUR).min(to) };

    let mut steps = vec![Step { at: from, spent_idr_micro: Micros::ZERO }];
    let (mut climbed, mut requests) = (Micros::ZERO, 0);
    let mut statement = c.prepare_cached(
        "SELECT hour, sum(cost), sum(requests) FROM usage_hours INDEXED BY usage_hours_key
         WHERE user_id = ?1 AND hour >= ?2 AND hour < ?3 AND key_id = ?4 GROUP BY hour",
    )?;
    let mut rows = statement.query((user, line.from, line.to, row.row))?;
    while let Some(hour) = rows.next()? {
        climbed = climbed.saturating_add(hour.get(1)?);
        requests += count(hour, 2)?;
        steps.push(Step { at: hour.get(0)?, spent_idr_micro: climbed });
    }
    // What was spent before the line begins is the difference: the key knows its sum.
    let before = row.key.spent_idr_micro.minus_or_zero(climbed);
    for step in &mut steps {
        step.spent_idr_micro = step.spent_idr_micro.saturating_add(before);
    }

    let refused = refused(c, user, row.row, stopped_at)?;
    let models = super::by_model(c, user, Some(row.row), line)?;
    let percent = |part: Micros| {
        let whole = i128::from(climbed.get().max(1));
        u8::try_from(i128::from(part.get()) * 100 / whole).unwrap_or(100)
    };
    Ok(Some(Story {
        cap_idr_micro: row.key.cap_idr_micro,
        from,
        to,
        steps,
        stopped_at,
        refused_count: row.refused,
        refused,
        requests,
        model_percent: models.first().map_or(0, |m| percent(m.amount_idr_micro)),
        model: models.into_iter().next().map(|m| m.name),
        largest_idr_micro: largest(c, row.row, line)?,
    }))
}

/// Refused for the cap since the stop, by hour.
fn refused(c: &Conn, user: UserId, key: KeyId, stopped_at: Ms) -> Result<Vec<Refusals>, StoreError> {
    let mut statement = c.prepare_cached(
        "SELECT first_at, last_at, count FROM refusals
         WHERE user_id = ?1 AND hour >= ?2 AND key_id = ?3 AND code = ?4 ORDER BY hour",
    )?;
    let mut rows = statement.query((user, hour_of(stopped_at), key, Code::KeyCap.as_str()))?;
    let mut hours: Vec<Refusals> = Vec::new();
    while let Some(row) = rows.next()? {
        let group = Refusals { first_at: row.get(0)?, at: row.get(1)?, times: count(row, 2)? };
        let Some(group) = group.since(stopped_at) else { continue };
        // Each model has a row of its own.
        match hours.last_mut().filter(|last| hour_of(last.at) == hour_of(group.at)) {
            Some(last) => {
                last.first_at = last.first_at.min(group.first_at);
                last.at = last.at.max(group.at);
                last.times += group.times;
            }
            None => hours.push(group),
        }
    }
    Ok(hours)
}

fn largest(c: &Conn, key: KeyId, line: Span) -> Result<Micros, StoreError> {
    let sql =
        "SELECT max(cost) FROM (SELECT cost FROM requests WHERE key_id = ?1 AND started_at >= ?2 AND started_at < ?3
                                      ORDER BY started_at DESC LIMIT 1000)";
    let largest: Option<Micros> = c.prepare_cached(sql)?.query_row((key, line.from, line.to), |r| r.get(0))?;
    Ok(largest.unwrap_or_default())
}
