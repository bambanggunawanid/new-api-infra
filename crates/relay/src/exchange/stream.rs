//! Events on their way to the customer, each as it comes.

use std::pin::pin;
use std::time::Duration;

use blance_money::{Micros, Price, Usage};
use blance_shapes::{Code, Live};
use blance_store::StoreError;
use blance_store::ledger::{self, Bill, Ending as Closing, Resized, Settle, is_worth_resizing};
use blance_wire::ending::Ending;
use blance_wire::error::{ApiError, judge_stream};
use bytes::Bytes;

use super::attempt::failed;
use super::{Broken, Exchange, HOLD_HEAD};
use crate::provider::Arriving;

/// A stream that is silent for this long is over (PAR-273).
const SILENCE: Duration = Duration::from_secs(300);
/// Pages that watch a request hear of its progress this often.
const PROGRESS: Duration = Duration::from_secs(1);

impl Exchange {
    /// Passes a stream on, or collects one for a customer who wants the answer in one piece.
    pub(super) async fn stream(&mut self, answer: &mut Arriving) -> Result<(), Broken> {
        if self.wants_stream && self.outlet.is_waiting() {
            self.begin_at = self.begin_at.min(self.relay.timer.now() + HOLD_HEAD);
        }
        let mut last_byte = self.relay.timer.now();
        loop {
            let piece = match self.wait(last_byte + SILENCE, pin!(answer.next())).await? {
                Some(Ok(piece)) => piece,
                Some(Err(broken)) => {
                    tracing::warn!(request = %self.id, why = %broken, "a provider broke an answer off");
                    return Err(Broken::Failed(failed()));
                }
                None => break,
            };
            last_byte = self.relay.timer.now();
            let out = self.eyes.see(piece).map_err(|_| Broken::Failed(failed()))?;
            self.after_seeing().await?;
            if let Some(error) = &self.eyes.seen().error {
                let error = judge_stream(error, &self.id.to_string());
                self.note_stream_error(&error);
                self.give_part(out).await?;
                return Err(Broken::Failed(error));
            }
            if self.eyes.seen().ended {
                Box::pin(self.finish_stream(out)).await?;
                // The provider may still be about to close the stream in an orderly way. Let it, so that the connection
                // can be used again.
                let rest = async { while let Some(Ok(_)) = answer.next().await {} };
                self.relay.timer.within(Duration::from_secs(1), rest).await;
                return Ok(());
            }
            self.give_part(out).await?;
        }
        let out = self.eyes.finish().map_err(|_| Broken::Failed(failed()))?;
        self.after_seeing().await?;
        if self.eyes.is_complete() {
            return Box::pin(self.finish_stream(out)).await;
        }
        self.give_part(out).await?;
        Err(Broken::Failed(match &self.eyes.seen().error {
            Some(error) => judge_stream(error, &self.id.to_string()),
            None => failed(),
        }))
    }

    /// Gives bytes in the middle of a stream. A collected answer is given at the end.
    async fn give_part(&mut self, out: Bytes) -> Result<(), Broken> {
        if self.wants_stream { self.give(out).await } else { Ok(()) }
    }

    /// The answer has reached its normal end. The settlement is queued before the last bytes go out, so the customer's next
    /// request always comes after it.
    async fn finish_stream(&mut self, last: Bytes) -> Result<(), Broken> {
        if !self.wants_stream {
            let body = self.eyes.take_body().ok_or_else(|| Broken::Failed(failed()))?;
            return self.give_whole(body).await;
        }
        let ending = if self.outlet.is_gone() { Ending::CustomerLeft } else { Ending::Complete };
        self.settle(ending, None);
        self.give(last).await?;
        if self.wants_receipt && self.outlet.is_open() {
            let receipt = self.receipt().await;
            self.give(receipt).await?;
        }
        Ok(())
    }

    /// Looks at what the last piece has changed.
    async fn after_seeing(&mut self) -> Result<(), Broken> {
        if !self.is_input_known {
            let seen = self.eyes.seen();
            if seen.input_reported() {
                self.is_input_known = true;
                self.follow_input().await?;
            } else if seen.written.any() {
                // This format says only at the end how much input it was.
                self.is_input_known = true;
                self.lower_input();
            }
        }
        let now = self.relay.timer.now();
        if now >= self.next_progress {
            self.next_progress = now + PROGRESS;
            self.tell_progress();
        }
        Ok(())
    }

    /// The provider has counted the input. The hold follows it (10-money.md 3.3).
    async fn follow_input(&mut self) -> Result<(), Broken> {
        let Some(used) = self.eyes.used() else { return Ok(()) };
        let price = self.plan.price.price;
        let Price::Tokens { .. } = price else { return Ok(()) };
        let input = Usage { output: 0, thinking: 0, ..used.usage };
        let output = Micros::of_tokens(self.reserved.limit, price.worst_output_rate(input.total_input()));
        let amount = price.cost(&input).saturating_add(output);
        if amount <= self.reserved.hold || !is_worth_resizing(self.reserved.hold, amount) {
            self.lower_hold(amount, Some(input.total_input()));
            return Ok(());
        }
        Box::pin(self.raise_hold(amount, input)).await
    }

    /// More input than was held for. Nothing goes to the customer before the credit for it is there.
    async fn raise_hold(&self, amount: Micros, input: Usage) -> Result<(), Broken> {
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
            Ok(Resized::NoRoom { .. }) => {
                Err(Broken::TooExpensive(ApiError::new(Code::InputLarger, Code::InputLarger.info().says)))
            }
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
    fn lower_input(&mut self) {
        let price = self.plan.price.price;
        let Price::Tokens { .. } = price else { return self.lower_hold(self.reserved.hold, None) };
        let input = self.likely_input.min(self.bound);
        // The same rates as at the reservation: which of them will count is still open.
        let Some(per_token) = self.held_per_input_token() else { return };
        let output = Micros::of_tokens(self.reserved.limit, price.worst_output_rate(self.bound));
        let amount = Micros::of_tokens(input, per_token).saturating_add(output);
        self.lower_hold(amount.min(self.reserved.hold), None);
    }

    /// What one token of input was held at.
    fn held_per_input_token(&self) -> Option<i64> {
        let output = self.plan.price.price.worst_output_rate(self.bound);
        let input = self.reserved.hold.minus_or_zero(Micros::of_tokens(self.reserved.limit, output));
        let bound = i64::try_from(self.bound).ok().filter(|bound| *bound > 0)?;
        Some(input.get() / bound)
    }

    /// Lowers the hold beside the stream: nobody waits for it. Pages that watch hear that the answer has begun.
    fn lower_hold(&self, amount: Micros, input_tokens: Option<u64>) {
        let (store, user, id) = (self.relay.store.clone(), self.caller.user, self.id);
        let (hold, request) = (self.reserved.hold, self.reserved.request);
        if !is_worth_resizing(hold, amount) || amount > hold {
            if store.live().is_wanted(user) {
                store.live().emit(user, first_byte(id, store.now(), input_tokens, hold));
            }
            return;
        }
        self.relay.tasks.spawn_to_the_end(async move {
            let lowered = store.write(move |tx| {
                if let Resized::Done { hold } | Resized::Kept { hold } = ledger::resize(tx, request, amount)? {
                    tx.emit(user, first_byte(id, tx.now(), input_tokens, hold));
                }
                Ok::<_, StoreError>(())
            });
            if let Err(error) = lowered.await {
                tracing::warn!(%error, request = %id, "a hold could not be lowered");
            }
        });
    }

    /// Tells the pages that watch how far the answer is. Counted by us, so estimated.
    fn tell_progress(&self) {
        let live = self.relay.store.live();
        if self.first_byte.is_none() || !live.is_wanted(self.caller.user) {
            return;
        }
        let used = self.verdict(Ending::Stopped).used;
        let cost = used.cost(&self.plan.price.price).min(self.reserved.hold);
        live.emit(
            self.caller.user,
            Live::Progress { request_id: self.id, output_tokens: used.usage.output, cost_idr_micro: cost },
        );
    }

    /// An error inside a stream can also be about the owner's account.
    fn note_stream_error(&self, error: &ApiError) {
        if error.code == Code::ModelUnavailable {
            let choice = self.choice();
            let why = self.eyes.seen().error.as_ref().map_or("", |error| error.message.as_str());
            self.relay.account_trouble(&choice.upstream, why);
        }
    }
}

fn first_byte(
    id: blance_common::Id<blance_common::Req>,
    at: blance_common::Ms,
    input_tokens: Option<u64>,
    held: Micros,
) -> Live {
    Live::FirstByte { request_id: id, at, input_tokens, held_idr_micro: held }
}
