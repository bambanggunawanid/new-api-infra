use std::time::Duration;

use blance_common::{Country, Id, Key as KeyRef, KeyId, ModelId, Ms, PriceId, ProviderId, Req, RequestId, UserId, Usr};
use blance_money::{Ask, CacheAsk, Grant, Micros, Price, grant};
use blance_shapes::{CapPeriod, Code, Endpoint, Live};
use rusqlite::OptionalExtension as _;

use super::notices::Cap;
use super::{key, period};
use crate::names::{AccountState, KeyStatus, Word};
use crate::rows::stored;
use crate::switches::{self, Asking, Switch};
use crate::{Conn, StoreError, Tx, facts};

/// The fewest output tokens worth sending a request for.
const FLOOR: u64 = 4_096;
/// After an answer that was cut because money was short, the next one is not cut again within this time.
const CUT_AGAIN: Duration = Duration::from_secs(120);

/// The most a request can cost (3.2), in the form that `grant` decides on.
///
/// `bound` is the upper estimate of its input, `asked` the output limit it asks for after the model's default and
/// maximum, `thinking` its thinking budget when it names one.
pub fn worst_case(price: &Price, bound: u64, cache: CacheAsk, asked: u64, thinking: Option<u64>) -> Ask {
    let floor = thinking.map_or(FLOOR, |budget| budget.saturating_add(FLOOR));
    Ask {
        input: price.worst_input(bound, cache),
        output_rate: price.worst_output_rate(bound),
        asked,
        floor: floor.min(asked),
    }
}

/// A request that wants to be sent.
#[derive(Clone, Debug)]
pub struct Reserve {
    pub id: Id<Req>,
    pub key: KeyId,
    pub model: ModelId,
    /// The provider it goes to first.
    pub provider: ProviderId,
    /// The price in force now; the request keeps it.
    pub price: PriceId,
    pub endpoint: Endpoint,
    pub streamed: bool,
    /// From [`worst_case`].
    pub ask: Ask,
    pub country: Option<Country>,
    /// Removed after 90 days.
    pub ip: Option<String>,
    /// `claude-code`, `openai-python`, `blance-cli` …
    pub client: Option<String>,
}

/// Whether a request may be sent. A refusal commits too: it can start a new period and mark the key as stopped.
#[derive(Clone, Debug, PartialEq)]
pub enum Admission {
    Reserved(Reserved),
    Refused(Refusal),
}

/// Money is held for the request: send it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reserved {
    pub request: RequestId,
    pub id: Id<Req>,
    pub user: UserId,
    pub key: KeyId,
    pub started_at: Ms,
    pub hold: Micros,
    /// The output limit to send. It is below what was asked when money is short.
    pub limit: u64,
    pub asked: u64,
    /// What the smaller side, key or balance, had left before this request.
    pub left: Micros,
    /// The key's cap was the smaller side, not the balance.
    pub key_was_smaller: bool,
}

impl Reserved {
    pub const fn is_lowered(&self) -> bool {
        self.limit < self.asked
    }
}

/// Why a request must not be sent.
#[derive(Clone, Debug, PartialEq)]
pub enum Refusal {
    /// The key does not exist, is paused, stopped or expired, or its account is not active.
    NotActive(Code),
    /// An emergency stop is set. With the code `model_unavailable` another provider may be tried.
    Switched(Switch),
    /// The account has only the welcome gift, and this model cannot be paid with it.
    GiftOnly,
    /// Key or balance do not cover it.
    Short(Short),
}

/// The numbers behind "not enough".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Short {
    /// `credit_reserved`, `api_key_spend_limit_exceeded` or `credit_balance_exhausted`
    pub code: Code,
    /// What the smaller side has left.
    pub left: Micros,
    /// The least it would have needed.
    pub least: Micros,
    /// The most it could have cost.
    pub most: Micros,
    /// The highest output limit that would have fitted.
    pub fits: u64,
    /// The key's last answer was already cut at this many tokens because money was short, and this one would be too.
    pub cut_at: Option<u64>,
}

impl Refusal {
    pub const fn code(&self) -> Code {
        match self {
            Self::NotActive(code) => *code,
            Self::Switched(switch) => switch.target.code(),
            Self::GiftOnly => Code::ModelNotAllowed,
            Self::Short(short) => short.code,
        }
    }
}

/// What the decision needs to know, read inside the transaction.
struct Account {
    user: UserId,
    user_id: Id<Usr>,
    user_state: AccountState,
    key_id: Id<KeyRef>,
    key_name: String,
    status: KeyStatus,
    expires_at: Option<Ms>,
    cap: Micros,
    period: CapPeriod,
    period_start: Ms,
    spent: Micros,
    held: Micros,
    is_stopped: bool,
    created_at: Ms,
    last_used_at: Option<Ms>,
    balance: Micros,
    wallet_held: Micros,
    paid: bool,
}

impl Account {
    fn read(c: &Conn, key: KeyId) -> Result<Option<Self>, StoreError> {
        let sql = "SELECT u.id, u.public_id, u.state, k.public_id, k.name, k.state, k.expires_at, k.cap, k.cap_period,
                          k.period_start, k.spent, k.held, k.stopped_at IS NOT NULL, k.created_at, k.last_used_at,
                          w.balance, w.held, w.paid
                   FROM api_keys k JOIN users u ON u.id = k.user_id JOIN wallets w ON w.user_id = k.user_id
                   WHERE k.id = ?1";
        Ok(c.prepare_cached(sql)?
            .query_row([key], |r| {
                Ok(Self {
                    user: r.get(0)?,
                    user_id: r.get(1)?,
                    user_state: r.get(2)?,
                    key_id: r.get(3)?,
                    key_name: r.get(4)?,
                    status: r.get(5)?,
                    expires_at: r.get(6)?,
                    cap: r.get(7)?,
                    period: r.get::<_, Word<_>>(8)?.0,
                    period_start: r.get(9)?,
                    spent: r.get(10)?,
                    held: r.get(11)?,
                    is_stopped: r.get(12)?,
                    created_at: r.get(13)?,
                    last_used_at: r.get(14)?,
                    balance: r.get(15)?,
                    wallet_held: r.get(16)?,
                    paid: r.get(17)?,
                })
            })
            .optional()?)
    }

    /// Why neither the account nor the key may be used now.
    fn closed(&self, now: Ms) -> Option<Code> {
        match (self.user_state, self.status) {
            (_, KeyStatus::Deleted) => Some(Code::InvalidApiKey),
            (AccountState::Active, KeyStatus::Active) => {
                self.expires_at.is_some_and(|at| at <= now).then_some(Code::KeyExpired)
            }
            (AccountState::Active, KeyStatus::Paused) => Some(Code::KeyPaused),
            (AccountState::Active, KeyStatus::Blocked) => Some(Code::KeyBlocked),
            _ => Some(Code::AccountOnHold),
        }
    }

    /// The period that began while nobody looked: what was spent and refused in the old one is over. `None`: none has.
    fn start_period(&mut self, moment: Ms) -> Option<Ms> {
        let start = period::due(self.period, self.created_at, self.period_start, moment)?;
        (self.period_start, self.spent, self.is_stopped) = (start, Micros::ZERO, false);
        Some(start)
    }

    fn moment(&self, now: Ms) -> Ms {
        period::moment(now, self.created_at, self.last_used_at)
    }

    /// Why not even the smallest request can be paid for.
    fn code_when_short(&self, least: Micros) -> Code {
        if self.balance.min(self.under_cap()) >= least { Code::CreditReserved } else { self.smaller_side() }
    }

    /// What the cap allows when nothing else runs. Below zero after a customer lowered the cap.
    fn under_cap(&self) -> Micros {
        self.cap - self.spent
    }

    /// The side that has less, as the refusal names it.
    fn smaller_side(&self) -> Code {
        if self.under_cap() < self.balance { Code::KeyCap } else { Code::BalanceExhausted }
    }

    fn left(&self) -> Micros {
        (self.balance - self.wallet_held).min(self.under_cap() - self.held)
    }
}

/// Whether this key can start any request now, as far as that is known before the body of the request (20-relay.md 5.3,
/// step 2): it and its account are active, and at least Rp 1 is left. Asked on a read connection, so a client that keeps
/// calling with an empty account never reaches the writer. `None`: go on.
pub fn can_start(c: &Conn, key: KeyId) -> Result<Option<Refusal>, StoreError> {
    let Some(mut account) = Account::read(c, key)? else {
        return Ok(Some(Refusal::NotActive(Code::InvalidApiKey)));
    };
    if let Some(code) = account.closed(c.now()) {
        return Ok(Some(Refusal::NotActive(code)));
    }
    account.start_period(account.moment(c.now()));
    let (least, left) = (Micros::rupiah(1), account.left());
    if left >= least {
        return Ok(None);
    }
    let code = account.code_when_short(least);
    let left = left.max(Micros::ZERO);
    Ok(Some(Refusal::Short(Short { code, left, least, most: least, fits: 0, cut_at: None })))
}

/// Holds the most a request can cost, or says why it must not be sent. One write transaction, before the provider is
/// called (3.2, 3.3).
pub fn reserve(tx: &Tx, r: &Reserve) -> Result<Admission, StoreError> {
    let refused = |refusal| Ok(Admission::Refused(refusal));
    let Some(mut account) = Account::read(tx, r.key)? else {
        return refused(Refusal::NotActive(Code::InvalidApiKey));
    };
    if let Some(code) = account.closed(tx.now()) {
        return refused(Refusal::NotActive(code));
    }
    let asking = Asking {
        user: account.user_id,
        key: account.key_id,
        model: r.model,
        provider: Some(r.provider),
        country: r.country,
    };
    if let Some(switch) = switches::standing(tx, &asking)? {
        return refused(Refusal::Switched(switch));
    }
    if !account.paid && account.balance >= Micros::rupiah(1) && !takes_gift(tx, r.model)? {
        return refused(Refusal::GiftOnly);
    }

    let started_at = account.moment(tx.now());
    let new_period = account.start_period(started_at);
    let left = account.left();
    let (hold, limit) = match grant(left, &r.ask) {
        Grant::Yes { hold, output } => {
            if output < r.ask.asked
                && let Some(cut_at) = was_just_cut(tx, r.key)?
            {
                let most = r.ask.input.saturating_add(Micros::of_tokens(r.ask.asked, r.ask.output_rate));
                let least = r.ask.input.saturating_add(Micros::of_tokens(r.ask.floor, r.ask.output_rate));
                let code = account.smaller_side();
                let short = Short { code, left, least, most, fits: output, cut_at: Some(cut_at) };
                return refuse(tx, r.key, &account, new_period.is_some(), short);
            }
            (hold, output)
        }
        Grant::No { least, most, fits } => {
            let code = account.code_when_short(least);
            let short = Short { code, left: left.max(Micros::ZERO), least, most, fits, cut_at: None };
            return refuse(tx, r.key, &account, new_period.is_some(), short);
        }
    };

    tx.prepare_cached("UPDATE wallets SET held = held + ?2 WHERE user_id = ?1")?.execute((account.user, hold))?;
    tx.prepare_cached(
        "UPDATE api_keys SET held = held + ?2, spent = ?3, period_start = ?4, last_used_at = ?5, stopped_at = NULL,
                near_told_at = CASE WHEN ?6 THEN NULL ELSE near_told_at END WHERE id = ?1",
    )?
    .execute((r.key, hold, account.spent, account.period_start, started_at, new_period.is_some()))?;
    let request = insert(tx, r, account.user, started_at, hold, limit)?;
    if tx.is_listened(account.user) {
        tx.emit(account.user, Live::Admitted { request: facts::request(tx, request)? });
        tx.emit(account.user, Live::Balance { balance: facts::balance(tx, account.user)? });
        if account.is_stopped || new_period.is_some() || account.last_used_at.is_none() {
            key::tell(tx, account.user, r.key)?;
        }
    }
    Ok(Admission::Reserved(Reserved {
        request,
        id: r.id,
        user: account.user,
        key: r.key,
        started_at,
        hold,
        limit,
        asked: r.ask.asked,
        left,
        key_was_smaller: account.smaller_side() == Code::KeyCap,
    }))
}

/// Writes the request and its hold. Both get the same time.
fn insert(tx: &Tx, r: &Reserve, user: UserId, at: Ms, hold: Micros, limit: u64) -> Result<RequestId, StoreError> {
    // An embedding has no output and so no limit.
    let limits = (r.ask.asked > 0).then(|| (stored(r.ask.asked), stored(limit)));
    let id = tx
        .prepare_cached(
            "INSERT INTO requests (public_id, user_id, key_id, model_id, provider_id, price_id, endpoint, streamed,
                                   started_at, limit_asked, limit_sent, hold_first, hold_last, client, ip, country)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?12, ?13, ?14, ?15)",
        )?
        .insert((
            r.id,
            user,
            r.key,
            r.model,
            r.provider,
            r.price,
            Word(r.endpoint),
            r.streamed,
            at,
            limits.map(|l| l.0),
            limits.map(|l| l.1),
            hold,
            &r.client,
            &r.ip,
            r.country,
        ))?;
    tx.prepare_cached(
        "INSERT INTO holds (request_id, user_id, key_id, amount, created_at, instance) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?
    .execute((id, user, r.key, hold, at, tx.instance()))?;
    Ok(RequestId(id))
}

/// Writes down what a refusal changes: a period that has begun, and a key that is now stopped at its cap.
fn refuse(tx: &Tx, id: KeyId, account: &Account, new_period: bool, short: Short) -> Result<Admission, StoreError> {
    let stops = short.code == Code::KeyCap && !account.is_stopped;
    if new_period {
        tx.prepare_cached(
            "UPDATE api_keys SET spent = 0, period_start = ?2, near_told_at = NULL, stopped_at = NULL WHERE id = ?1",
        )?
        .execute((id, account.period_start))?;
    }
    if stops {
        tx.prepare_cached("UPDATE api_keys SET stopped_at = ?2 WHERE id = ?1")?.execute((id, tx.now()))?;
        Cap {
            user: account.user,
            key_id: account.key_id,
            key_name: &account.key_name,
            cap: account.cap,
            period: account.period,
            period_start: account.period_start,
        }
        .reached(tx)?;
    }
    if stops || new_period {
        key::tell(tx, account.user, id)?;
    }
    Ok(Admission::Refused(Refusal::Short(short)))
}

/// Whether the welcome gift pays for this model (3.4).
fn takes_gift(tx: &Tx, model: ModelId) -> Result<bool, StoreError> {
    let sql = "SELECT EXISTS (SELECT 1 FROM models m, json_each(m.features) f WHERE m.id = ?1 AND f.value = 'gift')";
    Ok(tx.prepare_cached(sql)?.query_row([model], |r| r.get(0))?)
}

/// The limit at which the key's newest answer ended, when that was less than two minutes ago and only because money was
/// short. Coding tools then ask for the rest again and again, each time a billed request with a smaller limit.
///
/// The newest answer is looked for among the last 500 requests: with more than that at once this is not the pattern.
fn was_just_cut(tx: &Tx, key: KeyId) -> Result<Option<u64>, StoreError> {
    let sql = "SELECT limit_sent < limit_asked AND stop_reason IN ('max_tokens', 'length', 'max_output_tokens'),
                      limit_sent, ended_at
               FROM (SELECT id, limit_asked, limit_sent, stop_reason, ended_at FROM requests
                     WHERE key_id = ?1 ORDER BY started_at DESC LIMIT 500)
               WHERE ended_at IS NOT NULL ORDER BY ended_at DESC, id DESC LIMIT 1";
    let newest: Option<(Option<bool>, Option<i64>, Ms)> =
        tx.prepare_cached(sql)?.query_row([key], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?;
    Ok(match newest {
        Some((Some(true), Some(limit), ended)) if tx.now().since(ended) < CUT_AGAIN => u64::try_from(limit).ok(),
        _ => None,
    })
}
