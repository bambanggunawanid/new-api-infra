//! What arrived for an order: `orders.received`. Decisions of operators rely on it, so it says only what the provider
//! confirms now (35-security.md 8).
//!
//! `rupiah`: whole rupiah that are there. `before`: what an earlier answer had confirmed and the newest does not.
//! `withdrawn`: the count of questions at that moment; an answer whose question is older cannot bring the money back.

use blance_common::Ms;
use blance_money::Micros;
use blance_money::text::rupiah;
use blance_store::names::PayMethod;
use blance_store::{StoreError, Tx};
use serde_json::{Value, json};

use crate::adapter::{PaymentState, ProviderStatus};
use crate::ask::Asked;
use crate::number::Decimal;
use crate::order::{Order, Review};

/// Whole rupiah that this answer confirms. An invoice says nothing about what came in, so for crypto it is the share that
/// arrived of the amount the provider names, never of the amount of our order.
pub(crate) fn confirmed(status: &ProviderStatus) -> Option<i64> {
    use PaymentState::{Accepted, Expired, Failed, Paid, Underpaid};
    let amount = status.amount.filter(|_| status.is_rupiah)?;
    let arrived = match (status.state, &status.received) {
        (Paid, None) => Some(amount),
        // An invoice that ran out may still have got a part.
        (Expired | Failed, Some(crypto)) if !crypto.has_transfers => None,
        (Paid | Underpaid | Accepted | Expired | Failed, Some(crypto)) if !crypto.is_other_coin => {
            crypto.share?.of(amount)
        }
        _ => None,
    };
    arrived.filter(|whole| Micros::from_rupiah(*whole).is_ok())
}

/// The answer as it is stored.
fn facts(status: &ProviderStatus) -> Value {
    // Unix seconds, when the provider says it.
    let at = crate::number::whole(&status.record["paid_at"]).map(|seconds| Ms::new(seconds.saturating_mul(1_000)));
    let mut facts = json!({"rupiah": confirmed(status), "at": at});
    if let (Some(all), Some(Value::Object(more))) =
        (facts.as_object_mut(), status.received.as_ref().map(|r| r.facts.clone()))
    {
        all.extend(more);
    }
    facts
}

/// Brings `orders.received` up to date for an order without credit.
pub(crate) fn note(tx: &Tx, order: &mut Order, status: &ProviderStatus) -> Result<(), StoreError> {
    use PaymentState::{Accepted, Paid, Refunded, Underpaid};
    if matches!(status.state, Paid | Underpaid | Accepted) || confirmed(status).is_some() {
        return order.set_received(tx, facts(status));
    }
    let is_refund = status.state == Refunded;
    if !is_refund && order.received.is_none() {
        return Ok(());
    }
    let mut facts = order.received.clone().unwrap_or_else(|| json!({}));
    if is_refund {
        (facts["before"], facts["refunded"]) = (Value::Null, true.into());
    } else if let Some(arrived) = order.arrived() {
        facts["before"] = arrived.into();
    }
    (facts["rupiah"], facts["withdrawn"]) = (Value::Null, (order.checks + 1).into());
    order.set_received(tx, facts)
}

/// Whether a newer answer has already said the opposite. Two servers may ask at the same time.
pub(crate) fn is_outdated(order: &Order, status: &ProviderStatus, asked: &Asked) -> bool {
    if order.credited.is_positive() {
        return !status.state.means_money() && asked.checks < order.checks;
    }
    let withdrawn = order.received.as_ref().and_then(|facts| facts["withdrawn"].as_i64());
    status.state != PaymentState::Refunded && withdrawn.is_some_and(|at| asked.checks < at)
}

/// Why a paid order is not credited, and what an operator reads about it.
pub(crate) fn problem(order: &Order, status: &ProviderStatus) -> Option<(Review, String)> {
    if !status.is_rupiah {
        return Some((Review::CurrencyMismatch, String::new()));
    }
    if status.amount != Some(order.rupiah) {
        let said = status.amount.map_or_else(|| "no usable amount".to_owned(), |a| rupiah(Micros::rupiah(a)));
        let ours = rupiah(Micros::rupiah(order.rupiah));
        return Some((Review::AmountMismatch, format!("The provider says {said}, the order has {ours}.")));
    }
    if order.method != PayMethod::Crypto {
        return None;
    }
    // PAR-227: only USDT and USDC, and within one percent of the invoice's value the whole order is credited.
    if status.received.as_ref().is_some_and(|r| r.is_other_coin) {
        return Some((Review::OtherCoin, String::new()));
    }
    let Some(share) = status.received.as_ref().and_then(|r| r.share) else {
        return Some((Review::ValueUnknown, String::new()));
    };
    if share.off_by() <= Decimal::ONE_PERCENT {
        return None;
    }
    let review = if share > Decimal::ONE { Review::Overpaid } else { Review::Underpaid };
    Some((review, share_text(status)))
}

/// How much of a crypto invoice arrived, as a sentence.
pub(crate) fn share_text(status: &ProviderStatus) -> String {
    let share = status.received.as_ref().and_then(|r| r.share);
    share.map_or_else(|| "How much arrived is not known.".to_owned(), |s| format!("{s} of the invoice arrived."))
}
