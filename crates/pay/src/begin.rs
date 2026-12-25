//! The transactions behind the start of a payment: the limits and the row, the payment page, a start that failed.

use std::time::Duration;

use blance_common::{Ms, OrderId, UserId};
use blance_shapes::{Code, OrderState};
use blance_store::names::{AccountState, PayMethod, PayMode, PayProvider};
use blance_store::{Conn, StoreError, Tx, places};
use blance_vault::Purpose;
use rusqlite::params;

use crate::adapter::{Checkout, Contact};
use crate::apply::{account_state, reference_is_taken, to_review};
use crate::contact::order_contact;
use crate::order::{Order, Review};
use crate::state::By;
use crate::trail::{event, keep};
use crate::{PayError, reconcile};

const DAY: Duration = Duration::from_secs(24 * 3_600);
/// An unpaid page counts until this long after its end, because late money is still credited (PAR-198).
const LATE: Duration = Duration::from_secs(15 * 60);
/// Orders one customer may send to a provider in ten minutes (PAR-201).
const MOST_NEW: usize = 10;
const TEN_MINUTES: Duration = Duration::from_secs(600);
/// Nobody asks a provider for a payment page longer than this.
const ABANDONED: Duration = Duration::from_secs(60);

/// An order that passed every check outside the database.
#[derive(Clone)]
pub(crate) struct Checked {
    pub method: PayMethod,
    pub provider: PayProvider,
    pub mode: PayMode,
    pub rupiah: i64,
    pub channel: Option<String>,
    pub contact: Option<Contact>,
    pub signature_version: Option<i64>,
    pub country: Option<String>,
    pub form: String,
}

/// Counts and writes in one transaction, so that orders sent at the same moment cannot pass a limit together.
pub(crate) fn insert(tx: &Tx, user: UserId, new: &Checked) -> Result<(Order, bool), PayError> {
    if let Some(order) = Order::by_form(tx, &new.form)? {
        return Ok((order, false));
    }
    if account_state(tx, user)? != Some(AccountState::Active) {
        // PAR-204
        return Err(Code::AccountOnHold.into());
    }
    if reconcile::is_waiting_for_reconcile(tx)? {
        return Err(Code::PaymentsPaused.into());
    }
    let settings = tx.settings();
    let (now, pay) = (tx.now(), &settings.pay);
    let open = open_orders(tx, user)?;
    if open >= pay.open_orders {
        return Err(PayError::TooManyOpen(open));
    }
    let used = used_today(tx, user)?;
    if used.saturating_add(new.rupiah) > pay.daily_idr {
        return Err(PayError::DailyLimit { most: pay.daily_idr, left: (pay.daily_idr - used).max(0) });
    }
    let sql = "SELECT created_at FROM orders WHERE user_id = ?1 AND created_at > ?2 ORDER BY created_at";
    let recent = tx
        .prepare_cached(sql)?
        .query_map((user, now.minus(TEN_MINUTES)), |r| r.get(0))?
        .collect::<Result<Vec<Ms>, _>>()?;
    if let Some(first) = recent.first().filter(|_| recent.len() >= MOST_NEW) {
        return Err(PayError::RateLimited(first.plus(TEN_MINUTES).since(now)));
    }
    let id = new_id(tx)?;
    let contact = match &new.contact {
        Some(contact) => {
            let text = serde_json::to_vec(contact).map_err(|_| PayError::Internal)?;
            Some(tx.seal(Purpose::Customer, &places::order_contact(id), &text)?)
        }
        None => None,
    };
    let is_crypto = new.method == PayMethod::Crypto;
    tx.prepare_cached(
        "INSERT INTO orders (id, user_id, method, provider, provider_mode, channel, rupiah, state, signature_version,
                             created_at, updated_at, expires_at, contact_enc, country, notice_version, notice_at, form_token)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'created', ?8, ?9, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
    )?
    .execute(params![
        id,
        user,
        new.method,
        new.provider,
        new.mode,
        new.channel,
        new.rupiah,
        new.signature_version,
        now,
        now.plus(Duration::from_secs(u64::from(pay.minutes) * 60)),
        contact,
        new.country,
        // What was accepted, when and from where (PAR-239).
        is_crypto.then(|| settings.crypto.notice_version.clone()),
        is_crypto.then_some(now),
        new.form,
    ])?;
    let by = new.channel.as_deref().unwrap_or(new.provider.as_str());
    let amount = blance_money::text::rupiah(blance_money::Micros::rupiah(new.rupiah));
    event(tx, id, None, Some(OrderState::Created), "customer", &format!("{amount} by {by}"))?;
    Ok((Order::need(tx, id)?, true))
}

/// Takes over an order that was written but never sent to its provider. Only once, and only when nobody can be working on
/// it any more: two payment pages for one order would be two numbers, and only one of them is ours.
pub(crate) fn take_over(tx: &Tx, id: OrderId) -> Result<(Order, Option<Contact>), PayError> {
    const AGAIN: &str = "The payment page is asked for again.";
    let order = Order::need(tx, id)?;
    let is_waiting = order.state == OrderState::Created && order.provider_ref.is_none() && order.told_at.is_none();
    if !is_waiting || order.created_at.plus(ABANDONED) > tx.now() || order.was_noted(tx, AGAIN)? {
        return Ok((order, None));
    }
    order.remark(tx, "customer", AGAIN)?;
    let contact = order_contact(tx, id)?;
    Ok((order, Some(contact)))
}

/// A number that was never used, not even by an order that a restore has lost (PAR-195).
fn new_id(tx: &Tx) -> Result<OrderId, PayError> {
    let sql = "SELECT EXISTS (SELECT 1 FROM orders WHERE id = ?1) OR EXISTS (SELECT 1 FROM order_payloads WHERE order_id = ?1)";
    for _ in 0..10 {
        let id = OrderId::new(tx.now());
        if !tx.prepare_cached(sql)?.query_row([id], |r| r.get::<_, bool>(0))? {
            return Ok(id);
        }
    }
    Err(PayError::Internal)
}

/// Orders of this customer that can still be paid.
pub(crate) fn open_orders(c: &Conn, user: UserId) -> Result<u32, StoreError> {
    let sql = "SELECT count(*) FROM orders WHERE user_id = ?1 AND state IN ('created', 'pending') AND expires_at > ?2";
    Ok(c.prepare_cached(sql)?.query_row((user, c.now()), |r| r.get(0))?)
}

/// Whole rupiah of the last 24 hours that are credit or can become credit (PAR-198).
pub(crate) fn used_today(c: &Conn, user: UserId) -> Result<i64, StoreError> {
    let sql = "SELECT coalesce(sum(rupiah), 0) FROM orders WHERE user_id = ?1 AND created_at > ?2 AND
               (state IN ('created', 'pending', 'credited', 'needs_review', 'reversed') OR
                (state IN ('cancelled', 'expired', 'failed') AND provider_ref IS NOT NULL AND expires_at > ?3))";
    let now = c.now();
    Ok(c.prepare_cached(sql)?.query_row((user, now.minus(DAY), now.minus(LATE)), |r| r.get(0))?)
}

/// When the amounts that count today have fallen to `most`, if nothing new begins. An order counts for a day, or until a
/// payment page that was given up can no longer be paid.
pub(crate) fn falls_to(c: &Conn, user: UserId, most: i64) -> Result<Option<Ms>, StoreError> {
    let sql = "SELECT rupiah, iif(state IN ('cancelled', 'expired', 'failed'), min(created_at + ?2, expires_at + ?3),
                                  created_at + ?2) AS until
               FROM orders WHERE user_id = ?1 AND created_at > ?4 AND
               (state IN ('created', 'pending', 'credited', 'needs_review', 'reversed') OR
                (state IN ('cancelled', 'expired', 'failed') AND provider_ref IS NOT NULL AND expires_at > ?5))
               ORDER BY until";
    let (now, long) = (c.now(), |time: Duration| i64::try_from(time.as_millis()).unwrap_or(i64::MAX));
    let mut statement = c.prepare_cached(sql)?;
    let values = (user, long(DAY), long(LATE), now.minus(DAY), now.minus(LATE));
    let all = statement.query_map(values, |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<Vec<(i64, Ms)>, _>>()?;
    let mut left: i64 = all.iter().map(|(rupiah, _)| rupiah).sum();
    Ok(all.into_iter().find_map(|(rupiah, until)| {
        left -= rupiah;
        (left <= most).then_some(until)
    }))
}

/// The provider made a page. Whatever happened to the order in the meantime, its number and its page are kept.
pub(crate) fn store_checkout(tx: &Tx, id: OrderId, checkout: &Checkout) -> Result<Option<Order>, PayError> {
    let mut order = Order::need(tx, id)?;
    keep(tx, id.as_str(), order.provider, "create", &checkout.record)?;
    if order.provider_ref.as_ref().is_some_and(|known| *known != checkout.reference) {
        // A signed message has named another page of this order. That is the one the money belongs to.
        return Ok(None);
    }
    if order.provider_ref.is_none() && reference_is_taken(tx, &order, &checkout.reference)? {
        if order.state == OrderState::Created {
            to_review(tx, order, Review::DuplicateReference, "system", "")?;
        }
        return Ok(None);
    }
    // A time that makes no sense would close the page at once or leave it open for ever.
    let latest = order.created_at.plus(2 * DAY);
    let expires_at = checkout.expires_at.filter(|at| *at > tx.now() && *at <= latest).unwrap_or(order.expires_at);
    tx.prepare_cached(
        "UPDATE orders SET provider_ref = coalesce(provider_ref, ?2), checkout_url = ?3, pay_code = ?4, qr_text = ?5,
                expires_at = ?6, fee = coalesce(fee, ?7) WHERE id = ?1",
    )?
    .execute((
        id,
        &checkout.reference,
        &checkout.link,
        &checkout.pay_code,
        &checkout.qr_text,
        expires_at,
        checkout.fee,
    ))?;
    if order.state == OrderState::Created {
        let note = format!("{} made the payment page.", order.provider);
        order.go(tx, OrderState::Pending, By::Itself, "system", &note)?;
    }
    Order::find(tx, id).map_err(PayError::from)
}

/// The provider refused or did not answer.
pub(crate) fn store_failure(tx: &Tx, id: OrderId, why: &str) -> Result<Option<Order>, PayError> {
    let mut order = Order::need(tx, id)?;
    tx.prepare_cached("UPDATE orders SET last_error = ?2 WHERE id = ?1")?.execute((id, why))?;
    if order.state == OrderState::Created {
        order.go(tx, OrderState::Failed, By::Itself, "system", &format!("No payment page: {why}"))?;
    }
    Ok(None)
}
