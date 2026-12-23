//! What a provider's server tells us. The message is checked and kept, and then only starts a question to the provider.

use blance_common::OrderId;
use blance_shapes::OrderState;
use blance_store::names::PayProvider;
use blance_store::{Conn, StoreError, Tx};
use bytes::Bytes;
use http::HeaderMap;

use crate::adapter::{Adapters, AnswerKind, Callback, CallbackAnswer, PaymentState};
use crate::ask::{Outcome, Patience};
use crate::mask::shown;
use crate::order::Order;
use crate::trail::{Kept, keep};
use crate::{Pay, PayError, unknown};

/// How long a callback waits while the same order is asked about, seconds.
const WAIT: u64 = 20;

/// What to do with a callback whose signature is right.
enum Next {
    /// Ask the provider about this order, with this number when the order has none.
    Ask(OrderId, Option<String>),
    /// Everything is done already.
    Done,
    NotOurs,
}

impl Pay {
    /// Answers a callback. It never fails: a provider that gets a strange answer would only repeat itself.
    pub async fn callback(&self, provider: PayProvider, headers: &HeaderMap, body: Bytes) -> CallbackAnswer {
        const UNKNOWN: CallbackAnswer = CallbackAnswer { status: 404, content_type: "text/plain", body: "Not found" };
        let Some(adapter) = self.adapter(provider) else { return UNKNOWN };
        let Ok(_permit) = self.callbacks.try_acquire() else { return adapter.answer(AnswerKind::TryAgain) };
        let kind = self.work_on(adapter, headers, &body).await.unwrap_or_else(|error| {
            tracing::error!(%provider, %error, "a callback could not be worked on");
            AnswerKind::TryAgain
        });
        adapter.answer(kind)
    }

    async fn work_on(&self, adapter: &Adapters, headers: &HeaderMap, body: &Bytes) -> Result<AnswerKind, PayError> {
        let provider = adapter.name();
        let version = match adapter.claimed_order(body).and_then(|id| id.parse::<OrderId>().ok()) {
            Some(id) => self.store.read(move |c| signature_version(c, id, provider)).await?,
            None => None,
        };
        let callback = match adapter.verify(headers, body, &|_| version) {
            Ok(callback) => callback,
            Err(reason) => {
                tracing::warn!(%provider, %reason, bytes = body.len(), "a callback was refused");
                return Ok(AnswerKind::BadSignature);
            }
        };
        let (order, word) = (shown(&callback.order), shown(&callback.word));
        tracing::info!(%provider, order, word, "a callback arrived");
        if callback.is_other {
            return Ok(AnswerKind::Ignored);
        }
        match self.store.write(move |tx| receive(tx, provider, &callback)).await? {
            Next::NotOurs => Ok(AnswerKind::Ignored),
            Next::Done => Ok(AnswerKind::Accepted),
            Next::Ask(id, reference) => {
                let actor = format!("payment:{provider}");
                let outcome = self.refresh(id, &actor, Patience::Seconds(WAIT), reference).await?;
                Ok(match outcome {
                    // The provider sends it again, and the job asks as well.
                    Outcome::Busy | Outcome::NoAnswer { .. } => AnswerKind::TryAgain,
                    _ => AnswerKind::Accepted,
                })
            }
        }
    }
}

fn signature_version(c: &Conn, id: OrderId, provider: PayProvider) -> Result<Option<i64>, StoreError> {
    let order = Order::find(c, id)?.filter(|order| order.provider == provider);
    Ok(order.and_then(|order| order.signature_version))
}

/// Keeps the message and decides what follows.
fn receive(tx: &Tx, provider: PayProvider, callback: &Callback) -> Result<Next, PayError> {
    let known = match callback.order.parse::<OrderId>() {
        Ok(id) => Order::find(tx, id)?.filter(|order| order.provider == provider),
        Err(_) => None,
    };
    let Some(order) = known else {
        unknown_order(tx, provider, callback)?;
        return Ok(Next::NotOurs);
    };
    if order.provider_ref.as_deref().is_some_and(|reference| reference != callback.reference) {
        // About another payment than the one that belongs to this order: kept, and nothing else (PAR-216).
        tracing::error!(order = %order.id, "a callback names another payment than the order has");
        if keep(tx, order.id.as_str(), provider, "callback:other", &callback.record)? == Kept::New {
            order.remark(tx, &format!("payment:{provider}"), "Ignored: a message about another payment.")?;
        }
        return Ok(Next::NotOurs);
    }
    keep(tx, order.id.as_str(), provider, "callback", &callback.record)?;
    // The tenth message about a payment that is credited needs no tenth question (PAR-218).
    let is_done = matches!(order.state, OrderState::Credited | OrderState::Reversed);
    if is_done && callback.state == PaymentState::Paid {
        return Ok(Next::Done);
    }
    let reference = order.provider_ref.is_none().then(|| callback.reference.clone()).filter(|r| !r.is_empty());
    // The provider says so only a few times. Until it has answered our question the job goes on asking.
    tx.prepare_cached("UPDATE orders SET told_at = ?2, told_ref = coalesce(?3, told_ref) WHERE id = ?1")?.execute((
        order.id,
        tx.now(),
        &reference,
    ))?;
    Ok(Next::Ask(order.id, reference))
}

/// Money for an order that this database does not have. After a restore this may be the only trace of it, so it is kept
/// and the operators are told once (40-payments.md 6).
fn unknown_order(tx: &Tx, provider: PayProvider, callback: &Callback) -> Result<(), PayError> {
    tracing::error!(%provider, order = shown(&callback.order), "a callback is about an order that is not known here");
    Ok(unknown::remember(tx, provider, &callback.into())?)
}
