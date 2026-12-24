//! Events on their way to the customer, each as it comes.

use std::pin::pin;
use std::time::Duration;

use blance_shapes::Live;
use blance_wire::ending::Ending;
use blance_wire::error::{AccountSign, about_account, judge_stream};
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
                self.note_stream_error();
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
        self.settle(self.ending(), None);
        self.give(last).await?;
        if self.wants_receipt && self.outlet.is_open() {
            let receipt = self.receipt().await;
            self.give(receipt).await?;
        }
        Ok(())
    }

    /// Looks at what the last piece has changed.
    async fn after_seeing(&mut self) -> Result<(), Broken> {
        self.follow_input().await?;
        let now = self.relay.timer.now();
        if now >= self.next_progress {
            self.next_progress = now + PROGRESS;
            self.tell_progress();
        }
        Ok(())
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

    /// An error inside a stream can also be about the owner's account. Words alone do not count here: the request that
    /// could have the same ones is gone already.
    fn note_stream_error(&self) {
        let Some(error) = &self.eyes.seen().error else { return };
        if about_account(&error.kind, &error.code, &error.message) == Some(AccountSign::Name) {
            self.relay.account_trouble(&self.choice().upstream, &error.message);
        }
    }
}
