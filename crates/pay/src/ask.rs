//! Asking a provider how an order stands.

use std::time::Duration;

use blance_common::{Ms, OrderId};
use blance_store::{StoreError, Tx};

use crate::apply::apply;
use crate::order::Order;
use crate::{Pay, PayError};

/// What came of asking the provider about an order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The credit was added just now.
    Credited,
    /// Money arrived, but something does not fit: an operator decides.
    Review,
    /// Nothing or not enough has arrived yet.
    Waiting,
    Expired,
    Failed,
    /// Operators were told; the order is as it was.
    Alert,
    /// The answer was nothing new.
    Unchanged,
    /// The answer was about another payment. It was noted and changed nothing (PAR-216).
    OtherPayment,
    /// Somebody else is asking right now.
    Busy,
    /// The keys of this provider are not in the settings any more.
    NotConnected,
    /// The provider never gave a number for this order, so it cannot be asked.
    NoReference,
    /// The provider did not answer, or not usefully. `outage`: probably for nobody.
    NoAnswer {
        outage: bool,
    },
}

/// How long to wait for the turn of an order.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Patience {
    None,
    /// A callback: the provider waits for our answer, too.
    Seconds(u64),
}

/// How the order stood when the question began. Another server may apply a newer answer while this one is on its way.
#[derive(Clone, Debug, Default)]
pub(crate) struct Asked {
    /// The provider's number that was asked about.
    pub reference: Option<String>,
    pub checks: i64,
    pub told_at: Option<Ms>,
}

impl Pay {
    /// Asks the provider how an order stands and applies the answer. `reference` is a number that the provider itself has
    /// named, used when the answer to the creation was lost (40-payments.md 11).
    pub(crate) async fn refresh(
        &self,
        id: OrderId,
        actor: &str,
        patience: Patience,
        reference: Option<String>,
    ) -> Result<Outcome, PayError> {
        let turn = match patience {
            Patience::None => self.turns.now(id),
            Patience::Seconds(most) => self.turns.soon(id, Duration::from_secs(most)).await,
        };
        let Some(_turn) = turn else { return Ok(Outcome::Busy) };
        let order = self.store.read(move |c| Order::need(c, id)).await?;
        let provider = order.provider;
        let Some(adapter) = self.adapter(provider) else { return Ok(Outcome::NotConnected) };
        let reference = order.provider_ref.clone().or(reference).or_else(|| order.told_ref.clone());
        let question = order.question(reference.clone());
        if !adapter.can_read(&question) {
            return Ok(Outcome::NoReference);
        }
        let status = match adapter.read(&question).await {
            Ok(status) => status,
            Err(error) => {
                tracing::warn!(order = %id, %provider, %error, "the provider could not be asked");
                self.note_trouble(provider, &error).await;
                let (text, outage) = (format!("Asking the provider failed: {error}"), error.is_outage());
                self.store.write(move |tx| count(tx, id, Some(&text))).await?;
                return Ok(Outcome::NoAnswer { outage });
            }
        };
        let asked = Asked { reference, checks: order.checks, told_at: order.told_at };
        let actor = actor.to_owned();
        let applied = self.write_surely(id, move |tx| apply(tx, id, &status, &asked, &actor)).await;
        match &applied {
            Ok(outcome) => tracing::info!(order = %id, ?outcome, "the provider was asked"),
            Err(error) => {
                tracing::error!(order = %id, %provider, %error, "the provider's answer could not be applied");
                // It counts as asked, or this one order would be first in line for ever.
                let text = "The provider's answer could not be applied. The reason is in the log.";
                self.store.write(move |tx| count(tx, id, Some(text))).await?;
            }
        }
        applied
    }
}

/// Notes that the provider was asked now.
pub(crate) fn count(tx: &Tx, id: OrderId, error: Option<&str>) -> Result<(), StoreError> {
    tx.prepare_cached(
        "UPDATE orders SET checked_at = ?2, checks = checks + 1, last_error = coalesce(?3, last_error) WHERE id = ?1",
    )?
    .execute((id, tx.now(), error))?;
    Ok(())
}
