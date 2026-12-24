//! The hold of a running request follows what the provider says about the size of its input (10-money.md 3.3).

use blance_common::{Id, Ms, Req};
use blance_money::{Micros, Price, Usage};
use blance_shapes::{Code, Live};
use blance_store::ledger::{self, Bill, Ending as Closing, Resized, Settle, is_worth_resizing};
use blance_store::{StoreError, Tx};

use super::{Broken, Exchange};
use crate::words::usual;

impl Exchange {
    /// Looks whether the last piece of the answer says something about the input. It is followed once.
    pub(super) async fn follow_input(&mut self) -> Result<(), Broken> {
        if self.is_input_followed {
            return Ok(());
        }
        let seen = self.eyes.seen();
        if seen.input_reported() {
            self.is_input_followed = true;
            return self.take_real_input().await;
        }
        if seen.written.any() {
            // This format says only at the end how much input it was.
            self.is_input_followed = true;
            self.take_likely_input();
        }
        Ok(())
    }

    /// The provider has counted the input.
    async fn take_real_input(&mut self) -> Result<(), Broken> {
        let Some(used) = self.eyes.used() else { return Ok(()) };
        let price = self.plan.price.price;
        let Price::Tokens { .. } = price else { return Ok(()) };
        let input = Usage { output: 0, thinking: 0, ..used.usage };
        let output = Micros::of_tokens(self.reserved.limit, price.worst_output_rate(input.total_input()));
        let amount = price.cost(&input).saturating_add(output);
        if amount <= self.reserved.hold || !is_worth_resizing(self.reserved.hold, amount) {
            self.lower(amount, Some(input.total_input()));
            return Ok(());
        }
        Box::pin(self.raise(amount, input)).await
    }

    /// More input than was held for. Nothing goes to the customer before the credit for it is there.
    async fn raise(&self, amount: Micros, input: Usage) -> Result<(), Broken> {
        let request = self.reserved.request;
        let (provider, route) = (self.choice().provider, self.choice().route);
        let (user, id, tokens) = (self.caller.user, self.id, input.total_input());
        let raised = self
            .relay
            .store
            .write(move |tx| {
                let resized = ledger::resize(tx, request, amount)?;
                match resized {
                    Resized::NoRoom { .. } => {
                        // In the same transaction, or a crash in between would leave the loss unknown.
                        let settle = Settle {
                            usage: input,
                            bill: Bill::Us,
                            provider: Some(provider),
                            route: Some(route),
                            http_status: Some(402),
                            error_code: Some(Code::InputLarger.as_str().to_owned()),
                            ..Settle::new(request, Closing::Stopped)
                        };
                        ledger::settle(tx, &settle)?;
                    }
                    Resized::Done { hold } | Resized::Kept { hold } => {
                        tx.emit(user, first_byte(id, tx.now(), Some(tokens), hold));
                    }
                    Resized::Gone => {}
                }
                Ok::<_, StoreError>(resized)
            })
            .await;
        match raised {
            Ok(Resized::NoRoom { .. }) => Err(Broken::TooExpensive(usual(Code::InputLarger))),
            Ok(_) => Ok(()),
            // The settlement will raise the hold itself, as far as there is room.
            Err(error) => {
                tracing::error!(%error, request = %self.id, "a hold could not be raised");
                Ok(())
            }
        }
    }

    /// Before the provider has counted, the first output says that the input was accepted. The generous bound is then
    /// lowered to a likely size.
    fn take_likely_input(&self) {
        let price = self.plan.price.price;
        let Price::Tokens { .. } = price else { return self.lower(self.reserved.hold, None) };
        // The same rates as at the reservation: which of them will count is still open.
        let output = Micros::of_tokens(self.reserved.limit, price.worst_output_rate(self.bound));
        let input = self.reserved.hold.minus_or_zero(output);
        let Some(bound) = i64::try_from(self.bound).ok().filter(|bound| *bound > 0) else { return };
        let input = Micros::of_tokens(self.likely_input.min(self.bound), input.get() / bound);
        self.lower(input.saturating_add(output).min(self.reserved.hold), None);
    }

    /// Lowers the hold beside the stream: nobody waits for it. Pages that watch hear that the answer has begun.
    fn lower(&self, amount: Micros, input_tokens: Option<u64>) {
        let (store, user, id) = (self.relay.store.clone(), self.caller.user, self.id);
        let (hold, request) = (self.reserved.hold, self.reserved.request);
        if !is_worth_resizing(hold, amount) || amount > hold {
            if store.live().is_wanted(user) {
                store.live().emit(user, first_byte(id, store.now(), input_tokens, hold));
            }
            return;
        }
        self.relay.tasks.spawn_to_the_end(async move {
            let is_watched = store.live().is_wanted(user);
            let lower = move |tx: &Tx| {
                if let Resized::Done { hold } | Resized::Kept { hold } = ledger::resize(tx, request, amount)? {
                    tx.emit(user, first_byte(id, tx.now(), input_tokens, hold));
                }
                Ok::<_, StoreError>(())
            };
            // Without somebody who watches there is no hurry, and a commit of its own would keep the next customer waiting.
            let lowered = if is_watched { store.write(lower).await } else { store.write_whenever(lower).await };
            if let Err(error) = lowered {
                tracing::warn!(%error, request = %id, "a hold could not be lowered");
            }
        });
    }
}

fn first_byte(id: Id<Req>, at: Ms, input_tokens: Option<u64>, held: Micros) -> Live {
    Live::FirstByte { request_id: id, at, input_tokens, held_idr_micro: held }
}
