use blance_common::{Id, Key as KeyRef, KeyId, ModelId, Ms, PriceId, ProviderId, Req, RequestId, UserId, Usr};
use blance_money::{MAX_AMOUNT, Micros, Price, Usage, text};
use blance_shapes::{Live, RequestState};
use rusqlite::{OptionalExtension as _, params};

use super::notices::{self, Cap};
use super::period::{Moment, Span};
use super::{key, period};
use crate::facts::{self, BROUGHT_NOTHING};
use crate::names::Word;
use crate::rows::{self, PRICE, count, maybe_count, stored};
use crate::{StoreError, Tx};

/// Milliseconds in an hour: hourly totals are kept per UTC hour.
pub(super) const HOUR: i64 = 3_600_000;
/// No request has more tokens than this, whatever the row of its model says: a million times the largest context there is.
/// The totals of an hour have room for millions of such requests.
const MOST_TOKENS: u64 = 1_000_000_000_000;
/// Output above the limit that is still believed.
const OVER_LIMIT: u64 = 1_024;

/// How a request ended (3.3, "What each ending costs").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// Complete.
    Ok,
    /// The provider ended or failed after the first content.
    Cut,
    /// The customer disconnected.
    Left,
    /// Ended by us or on request.
    Stopped,
    /// An error before the first content, or the provider was never reached. Always free, and without tokens. What the
    /// provider has written for nobody is still on its bill: numbers that are given here count as our cost.
    Failed,
}

impl From<Ending> for RequestState {
    fn from(ending: Ending) -> Self {
        match ending {
            Ending::Ok => Self::Ok,
            Ending::Cut => Self::Cut,
            Ending::Left => Self::Left,
            Ending::Stopped => Self::Stopped,
            Ending::Failed => Self::Failed,
        }
    }
}

/// Who pays for what was used.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Bill {
    /// The customer, up to the hold and what key and balance still have room for. The rest is our loss.
    #[default]
    Customer,
    /// Nobody: the provider does not charge for it, for example a refusal. The tokens are still written down.
    Nobody,
    /// We do: the input was larger than the hold could be raised to, and the call was cancelled.
    Us,
}

/// The final numbers of a request.
#[derive(Clone, Debug, PartialEq)]
pub struct Settle {
    pub request: RequestId,
    pub ending: Ending,
    /// What was used: reported by the provider, or counted by us.
    pub usage: Usage,
    /// Parts that the provider prices one by one (`usage.iterations`). Empty for nearly every request. The charge is
    /// never below that of `usage`.
    pub parts: Vec<Usage>,
    /// `usage` was counted by us.
    pub estimated: bool,
    pub bill: Bill,
    /// The last provider tried. `None`: the one from the reservation.
    pub provider: Option<ProviderId>,
    /// Row number of the route that was used, for what it costs us.
    pub route: Option<i64>,
    pub http_status: Option<u16>,
    pub error_code: Option<String>,
    pub stop_reason: Option<String>,
    pub first_byte_at: Option<Ms>,
    /// Our own time before sending, microseconds.
    pub core_us: Option<i64>,
    /// The provider's id of the request.
    pub upstream_id: Option<String>,
}

impl Settle {
    /// Nothing used, nothing known. Fill in the rest: `Settle { usage, ..Settle::new(request, Ending::Ok) }`.
    pub fn new(request: RequestId, ending: Ending) -> Self {
        Self {
            request,
            ending,
            usage: Usage::default(),
            parts: Vec::new(),
            estimated: false,
            bill: Bill::Customer,
            provider: None,
            route: None,
            http_status: None,
            error_code: None,
            stop_reason: None,
            first_byte_at: None,
            core_us: None,
            upstream_id: None,
        }
    }
}

/// Which of several settlements this was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The first one: it counts.
    Closed,
    /// The hold had been released, because this server was taken for dead. It still counts, as far as there is room.
    Late,
    /// The request was settled before, or does not exist. Nothing changed.
    Nothing,
}

/// What the request cost.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settled {
    pub outcome: Outcome,
    /// Charged to the customer.
    pub cost: Micros,
    /// Our loss.
    pub absorbed: Micros,
    /// The hold at the end, raised if that was needed.
    pub hold: Micros,
    /// The customer's balance afterwards.
    pub balance: Micros,
    /// What the key's cap still allows afterwards. A period that is over by now no longer counts.
    pub key_left: Micros,
}

/// The request with everything that decides about it.
struct Row {
    id: Id<Req>,
    user: UserId,
    user_id: Id<Usr>,
    key: KeyId,
    key_id: Id<KeyRef>,
    key_name: String,
    model: ModelId,
    provider: ProviderId,
    price: PriceId,
    state: RequestState,
    started_at: Ms,
    limit_sent: Option<u64>,
    hold_last: Micros,
    cost: Micros,
    absorbed: Micros,
    context_tokens: u64,
    cap: Micros,
    span: Span,
    spent: Micros,
    held: Micros,
    near_told_at: Option<Ms>,
    /// The key's time now. Its period may have ended since, and no request has begun the next one yet.
    moment: Moment,
    is_deleted: bool,
    balance: Micros,
    wallet_held: Micros,
    low_below: Micros,
    low_told_at: Option<Ms>,
}

impl Row {
    fn read(tx: &Tx, request: RequestId) -> Result<Option<Self>, StoreError> {
        let sql =
            "SELECT r.public_id, r.user_id, u.public_id, r.key_id, k.public_id, k.name, r.model_id, r.provider_id,
                          r.price_id, r.state, r.started_at, r.limit_sent, r.hold_last, r.cost, r.absorbed,
                          m.context_tokens, k.cap, k.cap_period, k.period_start, k.spent, k.held, k.near_told_at,
                          k.created_at, k.last_used_at, w.balance, w.held, w.low_below, w.low_told_at, k.state = 'deleted'
                   FROM requests r JOIN users u ON u.id = r.user_id JOIN api_keys k ON k.id = r.key_id
                        JOIN models m ON m.id = r.model_id JOIN wallets w ON w.user_id = r.user_id
                   WHERE r.id = ?1";
        Ok(tx
            .prepare_cached(sql)?
            .query_row([request], |r| {
                let span = Span {
                    period: r.get::<_, Word<_>>(17)?.0,
                    start: r.get(18)?,
                    created_at: r.get(22)?,
                    last_used_at: r.get(23)?,
                };
                Ok(Self {
                    id: r.get(0)?,
                    user: r.get(1)?,
                    user_id: r.get(2)?,
                    key: r.get(3)?,
                    key_id: r.get(4)?,
                    key_name: r.get(5)?,
                    model: r.get(6)?,
                    provider: r.get(7)?,
                    price: r.get(8)?,
                    state: r.get::<_, Word<_>>(9)?.0,
                    started_at: r.get(10)?,
                    limit_sent: maybe_count(r, 11)?,
                    hold_last: r.get(12)?,
                    cost: r.get(13)?,
                    absorbed: r.get(14)?,
                    context_tokens: count(r, 15)?,
                    cap: r.get(16)?,
                    span,
                    spent: r.get(19)?,
                    held: r.get(20)?,
                    near_told_at: r.get(21)?,
                    moment: span.at(tx.now()),
                    is_deleted: r.get(28)?,
                    balance: r.get(24)?,
                    wallet_held: r.get(25)?,
                    low_below: r.get(26)?,
                    low_told_at: r.get(27)?,
                })
            })
            .optional()?)
    }

    /// A request belongs to the period in which it was reserved (3.4).
    fn is_in_period(&self) -> bool {
        self.span.contains(self.started_at)
    }

    /// What key and balance have beyond everything that is held. A hold of an earlier period is never raised.
    fn room(&self) -> Micros {
        if self.is_in_period() {
            (self.balance - self.wallet_held).min(self.cap - self.spent - self.held).max(Micros::ZERO)
        } else {
            Micros::ZERO
        }
    }

    /// What the cap allows once the key has spent and holds this much.
    fn key_left(&self, tx: &Tx, spent: Micros, held: Micros) -> Result<Micros, StoreError> {
        let spent = if self.moment.is_new {
            period::spent(tx, self.user, self.key, self.span.period, self.moment.window)?
        } else {
            spent
        };
        Ok(self.cap.minus_or_zero(spent + held))
    }

    fn nothing(&self, tx: &Tx) -> Result<Settled, StoreError> {
        Ok(Settled {
            outcome: Outcome::Nothing,
            cost: self.cost,
            absorbed: self.absorbed,
            hold: self.hold_last,
            balance: self.balance,
            key_left: self.key_left(tx, self.spent, self.held)?,
        })
    }
}

/// Ends a request, however it ended: releases the hold, charges, fills the row, counts the hour (3.3). Exactly once:
/// only the first caller finds the hold. It never fails because of the numbers it is given.
pub fn settle(tx: &Tx, s: &Settle) -> Result<Settled, StoreError> {
    let hold: Option<Micros> = tx
        .prepare_cached("DELETE FROM holds WHERE request_id = ?1 RETURNING amount")?
        .query_row([s.request], |r| r.get(0))
        .optional()?;
    let Some(row) = Row::read(tx, s.request)? else {
        return Err(StoreError::NotFound("the request to settle"));
    };
    match hold {
        Some(hold) => close(tx, s, s.ending.into(), &row, Some(hold)),
        // Its server was alive after all. Any other state means that it was settled before.
        None if row.state == RequestState::Lost => close(tx, s, s.ending.into(), &row, None),
        None => row.nothing(tx),
    }
}

/// Releases the hold of a request whose server is gone: free for the customer.
pub(super) fn lose(tx: &Tx, request: RequestId) -> Result<Option<Id<Req>>, StoreError> {
    let hold: Option<Micros> = tx
        .prepare_cached("DELETE FROM holds WHERE request_id = ?1 RETURNING amount")?
        .query_row([request], |r| r.get(0))
        .optional()?;
    let (Some(hold), Some(row)) = (hold, Row::read(tx, request)?) else { return Ok(None) };
    close(tx, &Settle::new(request, Ending::Failed), RequestState::Lost, &row, Some(hold))?;
    Ok(Some(row.id))
}

/// What a request used, priced.
struct Sum {
    usage: Usage,
    cost: Micros,
    provider_cost: Micros,
    is_long: bool,
    /// The numbers cannot be true.
    is_absurd: bool,
}

/// Takes only what can be true: input up to the model's context, output up to a little above the limit. Where the input
/// does not fit, the cheapest part is believed first.
fn clamp(usage: &Usage, context: u64, output: u64) -> Usage {
    let mut room = context.min(MOST_TOKENS);
    let mut fit = |tokens: u64| {
        let tokens = tokens.min(room);
        room -= tokens;
        tokens
    };
    let read = fit(usage.read);
    let write_5m = fit(usage.write_5m);
    let write_1h = fit(usage.write_1h);
    let input = fit(usage.input);
    let output = usage.output.min(output).min(MOST_TOKENS);
    Usage { input, write_5m, write_1h, read, output, thinking: usage.thinking.min(output) }
}

fn sum(tx: &Tx, s: &Settle, state: RequestState, row: &Row) -> Result<Sum, StoreError> {
    let brought_nothing = matches!(state, RequestState::Failed | RequestState::Lost);
    if brought_nothing && s.usage == Usage::default() {
        return Ok(Sum {
            usage: Usage::default(),
            cost: Micros::ZERO,
            provider_cost: Micros::ZERO,
            is_long: false,
            is_absurd: false,
        });
    }
    let output = row.limit_sent.unwrap_or(0).saturating_add(OVER_LIMIT);
    let usage = clamp(&s.usage, row.context_tokens, output);
    let parts: Vec<Usage> = s.parts.iter().map(|part| clamp(part, row.context_tokens, output)).collect();
    // The charge for parts that are priced one by one is never below that of the numbers for the whole.
    let priced = |price: &Price| {
        let parts = parts.iter().map(|part| price.cost(part)).fold(Micros::ZERO, Micros::saturating_add);
        price.cost(&usage).max(parts)
    };
    let sql = format!("SELECT p.cost, {PRICE} FROM prices p WHERE p.id = ?1");
    let (own_cost, price): (String, Price) =
        tx.prepare_cached(&sql)?.query_row([row.price], |r| Ok((r.get(0)?, rows::price(r, 1)?)))?;
    let cost = priced(&price);
    let provider_cost = route_cost(tx, s, row)?.or_else(|| rows::cost(&own_cost)).map_or(Micros::ZERO, |p| priced(&p));
    if brought_nothing {
        let provider_cost = provider_cost.min(MAX_AMOUNT);
        let usage = Usage::default();
        return Ok(Sum { usage, cost: Micros::ZERO, provider_cost, is_long: false, is_absurd: false });
    }
    let free = s.bill == Bill::Nobody;
    Ok(Sum {
        usage,
        cost: if free { Micros::ZERO } else { cost },
        provider_cost: if free { Micros::ZERO } else { provider_cost.min(MAX_AMOUNT) },
        is_long: price.rates_for(usage.total_input()).is_some_and(|(_, long)| long),
        is_absurd: !free && cost > MAX_AMOUNT,
    })
}

/// What this route costs us, when it is something else than the model's usual cost.
fn route_cost(tx: &Tx, s: &Settle, row: &Row) -> Result<Option<Price>, StoreError> {
    let cost: Option<String> = match s.route {
        Some(route) => {
            tx.prepare_cached("SELECT cost FROM routes WHERE id = ?1")?.query_row([route], |r| r.get(0)).optional()?
        }
        None => tx
            .prepare_cached(
                "SELECT cost FROM routes WHERE model_id = ?1 AND provider_id = ?2
                 ORDER BY enabled DESC, priority, id LIMIT 1",
            )?
            .query_row((row.model, s.provider.unwrap_or(row.provider)), |r| r.get(0))
            .optional()?,
    };
    Ok(cost.and_then(|cost| rows::cost(&cost)))
}

/// Closes a request whose hold was just deleted (`hold`), or which was released as lost before (`None`).
fn close(tx: &Tx, s: &Settle, state: RequestState, row: &Row, hold: Option<Micros>) -> Result<Settled, StoreError> {
    let sum = sum(tx, s, state, row)?;
    let held = hold.unwrap_or(Micros::ZERO);
    let (cost, absorbed) = if s.bill == Bill::Us {
        // We cancelled it: free for the customer, whatever the reported numbers are.
        (Micros::ZERO, sum.cost.min(MAX_AMOUNT))
    } else if sum.is_absurd {
        (held, Micros::ZERO)
    } else {
        // A cost above the hold raises the hold first, as far as there is room. What still does not fit is ours.
        let cost = sum.cost.min(held + row.room());
        (cost, sum.cost - cost)
    };
    let hold_last = hold.unwrap_or(row.hold_last).max(cost);
    let in_period = row.is_in_period();
    let spent = if in_period { row.spent + cost } else { row.spent };
    let balance = row.balance - cost;

    let is_low = cost.is_positive() && balance < row.low_below && row.low_told_at.is_none();
    tx.prepare_cached(
        "UPDATE wallets SET balance = ?2, held = held - ?3, strict_bound = max(strict_bound, ?4),
                low_told_at = CASE WHEN ?5 THEN ?6 ELSE low_told_at END WHERE user_id = ?1",
    )?
    .execute((row.user, balance, held, absorbed.is_positive(), is_low, tx.now()))?;
    // Every level is crossed once; a request that costs nothing crosses none. When the period is over by now, the key can
    // be used again, so nobody is told that it is at its cap. Of a deleted key nobody wants to hear any more.
    let counts = in_period && !row.moment.is_new && !row.is_deleted && cost.is_positive();
    let reached = counts && key::is_at_cap(row.cap, spent) && !key::is_at_cap(row.cap, row.spent);
    let near = counts && !reached && row.near_told_at.is_none() && key::is_near_cap(row.cap, spent);
    tx.prepare_cached(
        "UPDATE api_keys SET held = held - ?2, spent = ?3, spent_ever = spent_ever + ?4,
                near_told_at = CASE WHEN ?5 THEN ?6 ELSE near_told_at END WHERE id = ?1",
    )?
    .execute((row.key, held, spent, cost, near || reached, tx.now()))?;

    if hold.is_none() {
        uncount_lost(tx, row)?;
        tx.alert(
            format!("late:{}", row.id),
            format!(
                "Request {} was settled after its server had been taken for dead. Charged {}, not charged {}.",
                row.id,
                text::rupiah(cost),
                text::rupiah(absorbed)
            ),
        );
    }
    if sum.is_absurd {
        tx.alert(
            format!("numbers:{}", row.id),
            format!(
                "Request {} was reported with numbers that cannot be true. At most its reservation was charged: {}.",
                row.id,
                text::rupiah(cost)
            ),
        );
    }
    write(tx, s, state, row, &sum, (hold_last, cost, absorbed))?;
    count_hour(tx, s.request)?;

    if is_low {
        notices::low_balance(tx, row.user, row.user_id, balance)?;
    }
    if near || reached {
        let cap = Cap {
            user: row.user,
            key_id: row.key_id,
            key_name: &row.key_name,
            cap: row.cap,
            period: row.span.period,
            period_start: row.span.start,
        };
        if reached { cap.reached(tx)? } else { cap.near(tx, spent)? }
    }
    if tx.is_listened(row.user) {
        tx.emit(row.user, Live::Settled { request: facts::request(tx, s.request)? });
        tx.emit(row.user, Live::Balance { balance: facts::balance(tx, row.user)? });
        if near || reached {
            key::tell(tx, row.user, row.key)?;
        }
    }
    Ok(Settled {
        outcome: if hold.is_some() { Outcome::Closed } else { Outcome::Late },
        cost,
        absorbed,
        hold: hold_last,
        balance,
        key_left: row.key_left(tx, spent, row.held - held)?,
    })
}

/// Fills the row of the request. The provider is written before the hour is counted, because the hour takes it from here.
fn write(
    tx: &Tx,
    s: &Settle,
    state: RequestState,
    row: &Row,
    sum: &Sum,
    (hold_last, cost, absorbed): (Micros, Micros, Micros),
) -> Result<(), StoreError> {
    let usage = &sum.usage;
    tx.prepare_cached(
        "UPDATE requests SET state = ?2, ended_at = ?3, first_byte_at = ?4, http_status = ?5, error_code = ?6,
                stop_reason = ?7, tokens_plain = ?8, tokens_write_5m = ?9, tokens_write_1h = ?10, tokens_read = ?11,
                tokens_out = ?12, tokens_thinking = ?13, estimated = ?14, long_price = ?15, hold_last = ?16, cost = ?17,
                absorbed = ?18, provider_cost = ?19, core_us = ?20, upstream_id = ?21, provider_id = ?22 WHERE id = ?1",
    )?
    .execute(params![
        s.request,
        Word(state),
        tx.now().max(row.started_at),
        s.first_byte_at,
        s.http_status,
        s.error_code,
        s.stop_reason,
        stored(usage.input),
        stored(usage.write_5m),
        stored(usage.write_1h),
        stored(usage.read),
        stored(usage.output),
        stored(usage.thinking),
        s.estimated,
        sum.is_long,
        hold_last,
        cost,
        absorbed,
        sum.provider_cost,
        s.core_us,
        s.upstream_id,
        s.provider.unwrap_or(row.provider),
    ])?;
    Ok(())
}

/// Adds the request to the totals of the hour in which it started, never of the one in which it was settled (3.5).
fn count_hour(tx: &Tx, request: RequestId) -> Result<(), StoreError> {
    tx.prepare_cached(&format!(
        "INSERT INTO usage_hours (user_id, hour, key_id, model_id, provider_id, requests, failed, tokens_in, tokens_read,
                                  tokens_out, cost, provider_cost, absorbed)
         SELECT user_id, started_at - started_at % ?2, key_id, model_id, provider_id, 1, {BROUGHT_NOTHING},
                tokens_plain + tokens_write_5m + tokens_write_1h + tokens_read, tokens_read, tokens_out, cost,
                provider_cost, absorbed
         FROM requests r WHERE id = ?1
         ON CONFLICT DO UPDATE SET requests = requests + 1, failed = failed + excluded.failed,
             tokens_in = tokens_in + excluded.tokens_in, tokens_read = tokens_read + excluded.tokens_read,
             tokens_out = tokens_out + excluded.tokens_out, cost = cost + excluded.cost,
             provider_cost = provider_cost + excluded.provider_cost, absorbed = absorbed + excluded.absorbed"
    ))?
    .execute((request, HOUR))?;
    Ok(())
}

/// Takes a request that was counted as lost out of its hour again. It is counted anew with its real numbers, and perhaps
/// with another provider.
fn uncount_lost(tx: &Tx, row: &Row) -> Result<(), StoreError> {
    let place = (row.user, row.started_at.get() - row.started_at.get() % HOUR, row.key, row.model, row.provider);
    tx.prepare_cached(
        "UPDATE usage_hours SET requests = requests - 1, failed = failed - 1
         WHERE user_id = ?1 AND hour = ?2 AND key_id = ?3 AND model_id = ?4 AND provider_id = ?5",
    )?
    .execute(place)?;
    tx.prepare_cached(
        "DELETE FROM usage_hours
         WHERE user_id = ?1 AND hour = ?2 AND key_id = ?3 AND model_id = ?4 AND provider_id = ?5 AND requests = 0",
    )?
    .execute(place)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn money_3_3_numbers_are_clamped_and_the_cheapest_input_is_believed_first() {
        let huge =
            Usage { input: u64::MAX, write_5m: u64::MAX, write_1h: 5, read: 40, output: u64::MAX, thinking: u64::MAX };
        let real = clamp(&huge, 100, 10);
        assert_eq!(real, Usage { input: 0, write_5m: 60, write_1h: 0, read: 40, output: 10, thinking: 10 });
        assert_eq!(real.total_input(), 100);
        let small = Usage { input: 1, write_5m: 2, write_1h: 3, read: 4, output: 5, thinking: 2 };
        assert_eq!(clamp(&small, 100, 10), small);
    }

    #[test]
    fn every_ending_has_its_state() {
        for (ending, state) in [
            (Ending::Ok, "ok"),
            (Ending::Cut, "cut"),
            (Ending::Left, "left"),
            (Ending::Stopped, "stopped"),
            (Ending::Failed, "failed"),
        ] {
            assert_eq!(RequestState::from(ending).as_str(), state);
        }
    }
}
