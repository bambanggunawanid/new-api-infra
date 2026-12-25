//! One request with its arithmetic, or the story of a refused one (PAR-066, 068, 071; 50-web.md 0.12).

use blance_accounts::Customer;
use blance_common::{Id, KeyId, Ms, PriceId, Req, UserId};
use blance_money::{Micros, Price, Usage as Tokens};
use blance_shapes::{Key, KeyState, Line, LineKind, Receipt, RequestRow, RequestState};
use blance_store::{Conn, StoreError, facts};
use rusqlite::{OptionalExtension as _, Row};
use serde::Serialize;

use crate::keys::{KeyRow, Story, load_one, row_of, story};
use crate::log::{RefusedGroup, explain, refused_one};
use crate::pace::Raise;
use crate::sql::count;

/// What stands behind the id of a request.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "is")]
pub enum RequestPage {
    /// It ran, or still runs.
    Request(Box<RequestDetail>),
    /// It was refused before it began: the newest one of its group.
    Refused(Box<RefusedDetail>),
}

/// A request with everything its owner may know about it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RequestDetail {
    #[serde(flatten)]
    pub receipt: Receipt,
    pub tile: u32,
    pub first_byte_at: Option<Ms>,
    pub ended_at: Option<Ms>,
    /// `/v1/messages`
    pub path: &'static str,
    /// The address it came from. Removed after 90 days.
    pub address: Option<String>,
    /// The program that sent it: `claude-code`, `openai-python` …
    pub client: Option<String>,
    /// Output tokens a second, from the first token on.
    pub per_second: Option<u64>,
    /// The answer limit was lowered because money was short, and the answer ended there. Otherwise nobody needs to know.
    pub lowered: Option<Lowered>,
    /// The sentence and the advice for its error code.
    pub says: Option<&'static str>,
    pub fix: Option<&'static str>,
    /// The key as it is now. `None`: it was deleted.
    pub key: Option<Key>,
}

/// "The answer limit was lowered from 32.000 to 9.100 tokens because the key had Rp 4.240 left."
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Lowered {
    pub asked: u64,
    pub sent: u64,
    pub left_idr_micro: Micros,
    /// The key's cap was short; otherwise the balance of the account.
    pub by_key: bool,
}

/// A refused request.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RefusedDetail {
    #[serde(flatten)]
    pub group: RefusedGroup,
    /// The key as it is now. `None`: it was deleted, or there were many.
    pub key: Option<KeyRow>,
    /// The highest answer limit that would have been accepted. `None`: not even a short answer, or it was not about money.
    pub fits: Option<u64>,
    /// When the key is stopped at its cap: how that came, and amounts to raise it by.
    pub story: Option<Story>,
    pub raise: Vec<Raise>,
}

/// Why an answer ends at its limit, in the words of the three formats.
const AT_LIMIT: [&str; 3] = ["max_tokens", "length", "max_output_tokens"];

const COLUMNS: &str = "r.price_id, r.tokens_plain, r.tokens_write_5m, r.tokens_write_1h, r.tokens_read, r.tokens_out, \
     r.tokens_thinking, r.long_price, r.limit_asked, r.limit_sent, r.limit_left, r.limit_by_key, r.hold_first, r.hold_last, \
     r.cost, r.stop_reason, r.first_byte_at, r.ended_at, r.ip, r.client, r.key_id, k.tile, k.state = 'deleted', r.absorbed";

/// A row of `requests` as far as a receipt needs it.
struct Found {
    request: RequestRow,
    price: PriceId,
    tokens: Tokens,
    long_price: bool,
    limits: [Option<u64>; 2],
    left: Option<Micros>,
    by_key: Option<bool>,
    holds: [Micros; 2],
    cost: Micros,
    absorbed: Micros,
    stop_reason: Option<String>,
    times: [Option<Ms>; 2],
    address: Option<String>,
    client: Option<String>,
    key: KeyId,
    tile: u32,
    key_is_gone: bool,
}

fn read(row: &Row<'_>) -> rusqlite::Result<Found> {
    const AT: usize = 18;
    let limit = |column: usize| -> rusqlite::Result<Option<u64>> {
        Ok(row.get::<_, Option<i64>>(AT + column)?.and_then(|n| u64::try_from(n).ok()))
    };
    Ok(Found {
        request: facts::read_request(row)?,
        price: row.get(AT)?,
        tokens: Tokens {
            input: count(row, AT + 1)?,
            write_5m: count(row, AT + 2)?,
            write_1h: count(row, AT + 3)?,
            read: count(row, AT + 4)?,
            output: count(row, AT + 5)?,
            thinking: count(row, AT + 6)?,
        },
        long_price: row.get(AT + 7)?,
        limits: [limit(8)?, limit(9)?],
        left: row.get(AT + 10)?,
        by_key: row.get(AT + 11)?,
        holds: [row.get(AT + 12)?, row.get(AT + 13)?],
        cost: row.get(AT + 14)?,
        stop_reason: row.get(AT + 15)?,
        times: [row.get(AT + 16)?, row.get(AT + 17)?],
        address: row.get(AT + 18)?,
        client: row.get(AT + 19)?,
        key: row.get(AT + 20)?,
        tile: row.get(AT + 21)?,
        key_is_gone: row.get(AT + 22)?,
        absorbed: row.get(AT + 23)?,
    })
}

fn find(c: &Conn, user: Option<UserId>, id: Id<Req>) -> Result<Option<Found>, StoreError> {
    let sql = format!(
        "SELECT {}, {COLUMNS} FROM requests r {} WHERE r.public_id = ?1 AND (?2 IS NULL OR r.user_id = ?2)",
        facts::REQUEST_COLUMNS,
        facts::REQUEST_JOINS
    );
    Ok(c.prepare_cached(&sql)?.query_row((id, user), read).optional()?)
}

/// The lines whose sum is the cost. Empty when nothing was charged. `absorbed` is what the request cost beyond that.
fn lines(price: &Price, tokens: &Tokens, long: bool, cost: Micros, absorbed: Micros) -> Vec<Line> {
    if cost.is_zero() {
        return Vec::new();
    }
    let mut lines = priced(price, tokens, long);
    let sum = lines.iter().fold(Micros::ZERO, |sum, line| sum.saturating_add(line.cost_idr_micro));
    let more = cost.saturating_add(absorbed) - sum;
    // Numbers that cannot be true were charged with their hold only: then the lines are more than was used.
    let less = Micros::ZERO - absorbed + more.min(Micros::ZERO);
    for (kind, amount) in [(LineKind::Parts, more.max(Micros::ZERO)), (LineKind::NotCharged, less)] {
        if !amount.is_zero() {
            lines.push(Line { kind, tokens: 0, rate_idr_per_mtok: 0, cost_idr_micro: amount });
        }
    }
    lines
}

/// What the tokens of a request cost, by their kind.
fn priced(price: &Price, tokens: &Tokens, long: bool) -> Vec<Line> {
    let rates = match price {
        Price::Request { each } => {
            let line = Line { kind: LineKind::Request, tokens: 0, rate_idr_per_mtok: 0, cost_idr_micro: *each };
            return vec![line];
        }
        Price::Tokens { long: Some(prices), .. } if long => prices.rates,
        Price::Tokens { base, .. } => *base,
    };
    [
        (LineKind::Input, tokens.input, rates.input),
        (LineKind::CacheWrite5m, tokens.write_5m, rates.write_5m),
        (LineKind::CacheWrite1h, tokens.write_1h, rates.write_1h),
        (LineKind::CacheRead, tokens.read, rates.read),
        (LineKind::Output, tokens.output, rates.output),
    ]
    .into_iter()
    .filter(|line| line.1 > 0)
    .map(|(kind, tokens, rate)| Line {
        kind,
        tokens,
        rate_idr_per_mtok: rate,
        cost_idr_micro: Micros::of_tokens(tokens, rate),
    })
    .collect()
}

fn receipt_of(c: &Conn, found: &Found) -> Result<Receipt, StoreError> {
    let price = facts::price(c, found.price)?;
    let runs = found.request.state == RequestState::Running;
    Ok(Receipt {
        request: found.request.clone(),
        lines: if runs {
            Vec::new()
        } else {
            lines(&price, &found.tokens, found.long_price, found.cost, found.absorbed)
        },
        long_price: found.long_price,
        thinking_tokens: found.tokens.thinking,
        held_first_idr_micro: found.holds[0],
        held_last_idr_micro: found.holds[1],
        returned_idr_micro: if runs {
            Micros::ZERO
        } else {
            found.holds[0].max(found.holds[1]).minus_or_zero(found.cost)
        },
        limit_asked: found.limits[0],
        limit_sent: found.limits[1],
        stop_reason: found.stop_reason.clone(),
    })
}

fn detail_of(c: &Conn, found: Found) -> Result<RequestDetail, StoreError> {
    let receipt = receipt_of(c, &found)?;
    let at_limit = found.stop_reason.as_deref().is_some_and(|reason| AT_LIMIT.contains(&reason));
    let lowered = match (found.limits, found.left) {
        ([Some(asked), Some(sent)], Some(left)) if at_limit && sent < asked => {
            Some(Lowered { asked, sent, left_idr_micro: left, by_key: found.by_key.unwrap_or(false) })
        }
        _ => None,
    };
    let answered = found.times[0].zip(found.times[1]).map(|(first, end)| end.get() - first.get());
    let code = found.request.error_code.as_deref();
    let (says, fix) = code.map(explain).unzip();
    Ok(RequestDetail {
        tile: found.tile,
        first_byte_at: found.times[0],
        ended_at: found.times[1],
        path: found.request.endpoint.path(),
        per_second: answered
            .and_then(|ms| u64::try_from(ms).ok())
            .filter(|ms| *ms >= 500 && found.tokens.output > 0)
            .map(|ms| found.tokens.output.saturating_mul(1_000) / ms),
        lowered,
        says,
        fix,
        key: if found.key_is_gone { None } else { Some(facts::key(c, found.key)?) },
        address: found.address,
        client: found.client,
        receipt,
    })
}

/// The request with this id. A refused one is found while it is the newest of its hour.
pub fn request(c: &Conn, who: &Customer, id: Id<Req>) -> Result<RequestPage, StoreError> {
    if let Some(found) = find(c, Some(who.user), id)? {
        return Ok(RequestPage::Request(Box::new(detail_of(c, found)?)));
    }
    let group = refused_one(c, who.user, id)?.ok_or(StoreError::NotFound("the request"))?;
    let key = match group.key_id {
        Some(id) => match row_of(c, who, id) {
            Ok(row) => Some(load_one(c, who.user, &who.zone, row)?),
            Err(StoreError::NotFound(_)) => None,
            Err(error) => return Err(error),
        },
        None => None,
    };
    let stopped = key.as_ref().filter(|row| row.key.state == KeyState::AtCap);
    Ok(RequestPage::Refused(Box::new(RefusedDetail {
        fits: fits(c, &group),
        story: stopped.map(|row| story(c, who.user, &who.zone, row)).transpose()?.flatten(),
        raise: stopped.map(KeyRow::raises).unwrap_or_default(),
        key,
        group,
    })))
}

/// The receipt alone, as the account API sends it. A refused request has none.
pub fn receipt(c: &Conn, who: &Customer, id: Id<Req>) -> Result<Receipt, StoreError> {
    let found = find(c, Some(who.user), id)?.ok_or(StoreError::NotFound("the request"))?;
    receipt_of(c, &found)
}

/// The same for an operator: of any customer.
pub(crate) fn of_anybody(c: &Conn, id: Id<Req>) -> Result<RequestDetail, StoreError> {
    detail_of(c, find(c, None, id)?.ok_or(StoreError::NotFound("the request"))?)
}

/// What an answer may have cost at the most with the money that was left, in tokens.
fn fits(c: &Conn, group: &RefusedGroup) -> Option<u64> {
    let (left, needed, limit) = (group.left_idr_micro?, group.needed_idr_micro?, group.limit?);
    let catalogue = c.catalogue();
    let price = &catalogue.model(&group.model)?.price_at(c.now())?.price;
    let rate = price.worst_output_rate(group.tokens.unwrap_or(0));
    if rate <= 0 || needed <= left {
        return None;
    }
    let short = u64::try_from(needed.get() - left.get()).ok()?;
    let over = short.div_ceil(u64::try_from(rate).ok()?);
    limit.checked_sub(over).filter(|fits| *fits > 0)
}

#[cfg(test)]
mod tests {
    use blance_money::{LongRates, Rates};

    use super::*;

    #[test]
    fn par_066_the_lines_add_up_to_the_cost_with_every_kind_of_price() {
        const RP: fn(i64) -> Micros = Micros::rupiah;
        let base = Rates { input: 48_900, output: 244_500, write_5m: 61_125, write_1h: 97_800, read: 4_890 };
        let rates = Rates { input: 97_800, output: 366_750, write_5m: 122_250, write_1h: 195_600, read: 9_780 };
        let long = Price::Tokens { base, long: Some(LongRates { over: 200_000, rates }) };
        for tokens in [
            Tokens { input: 2_705, output: 1_313, ..Tokens::default() },
            Tokens { input: 10, write_5m: 300, write_1h: 20, read: 150_000, output: 900, thinking: 100 },
            Tokens { input: 210_000, read: 1, output: 5, ..Tokens::default() },
        ] {
            let cost = long.cost(&tokens);
            let is_long = tokens.total_input() > 200_000;
            for (charged, absorbed) in [(cost, RP(0)), (cost - RP(1), RP(1)), (cost + RP(7), RP(3))] {
                let lines = lines(&long, &tokens, is_long, charged, absorbed);
                assert_eq!(lines.iter().map(|l| l.cost_idr_micro).sum::<Micros>(), charged, "{lines:?}");
            }
            let lines = lines(&long, &tokens, is_long, cost, RP(0));
            assert!(lines.iter().all(|line| line.tokens > 0));
        }
        let each = Price::Request { each: RP(150) };
        let of_each = |cost, absorbed| {
            let lines = lines(&each, &Tokens::default(), false, cost, absorbed);
            lines.into_iter().map(|line| (line.kind, line.cost_idr_micro)).collect::<Vec<_>>()
        };
        assert_eq!(of_each(RP(150), RP(0)), [(LineKind::Request, RP(150))]);
        assert_eq!(of_each(RP(100), RP(50)), [(LineKind::Request, RP(150)), (LineKind::NotCharged, RP(-50))]);
        assert_eq!(of_each(RP(20), RP(0)), [(LineKind::Request, RP(150)), (LineKind::NotCharged, RP(-130))]);
        assert!(of_each(RP(0), RP(150)).is_empty(), "free");
    }
}
