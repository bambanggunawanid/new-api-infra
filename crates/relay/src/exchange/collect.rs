//! Answers in one piece. They are collected, because the customer's status and the settlement both come before their first
//! byte.

use std::pin::pin;
use std::time::Duration;

use axum::body::Body;
use blance_shapes::Code;
use blance_wire::convert::LARGEST_ANSWER;
use blance_wire::ending::Ending;
use blance_wire::error::{ApiError, judge_stream};
use bytes::{Bytes, BytesMut};
use http::{Response, header};

use super::attempt::failed;
use super::{Broken, Exchange};
use crate::admit::budget::Room;
use crate::headers;
use crate::provider::Arriving;

/// The provider writes the answer when it has it, so there is no reason to stop in the middle.
const SILENCE: Duration = Duration::from_secs(300);

impl Exchange {
    /// Reads a whole answer in the provider's own format.
    pub(super) async fn collect(&mut self, answer: &mut Arriving) -> Result<(), Broken> {
        let mut room = self.answer_room();
        let (mut first, mut all) = (None::<Bytes>, BytesMut::new());
        let mut last_byte = self.relay.timer.now();
        while let Some(piece) = self.wait(last_byte + SILENCE, pin!(answer.next())).await? {
            last_byte = self.relay.timer.now();
            let Ok(piece) = piece else { break };
            let length = all.len() + first.as_ref().map_or(0, Bytes::len) + piece.len();
            if length > LARGEST_ANSWER || !room.grow_for_answer(piece.len() as u64) {
                tracing::error!(request = %self.id, length, "an answer is too large to be kept");
                return Err(Broken::Failed(ApiError::new(Code::Busy, Code::Busy.info().says)));
            }
            // The usual answer comes in one piece, which is kept as it is.
            if first.is_none() && all.is_empty() {
                first = Some(piece);
                continue;
            }
            if let Some(first) = first.take() {
                all.extend_from_slice(&first);
            }
            all.extend_from_slice(&piece);
        }
        let body = first.unwrap_or_else(|| all.freeze());
        self.eyes.read(&body);
        if let Some(error) = &self.eyes.seen().error {
            return Err(Broken::Failed(judge_stream(error, &self.id.to_string())));
        }
        if !self.eyes.is_complete() {
            return Err(Broken::Failed(failed()));
        }
        self.give_whole(body).await
    }

    /// Settles a complete answer and hands it over.
    pub(super) async fn give_whole(&mut self, body: Bytes) -> Result<(), Broken> {
        let ending = if self.outlet.is_gone() { Ending::CustomerLeft } else { Ending::Complete };
        self.first_byte = Some((self.relay.timer.now(), self.relay.store.now()));
        self.settle(ending, None);
        if !self.outlet.is_waiting() {
            // The head went out long ago, so there is no place for a receipt.
            return self.give(body).await;
        }
        let mut answer = Response::new(Body::empty());
        self.dress(answer.headers_mut());
        headers::set(answer.headers_mut(), header::CONTENT_TYPE.as_str(), "application/json");
        headers::set(answer.headers_mut(), header::CACHE_CONTROL.as_str(), "no-store, no-transform");
        if self.wants_receipt {
            self.receipt_headers(answer.headers_mut()).await;
        }
        self.http_status = 200;
        self.bytes_out = body.len() as u64;
        *answer.body_mut() = Body::from(body);
        self.outlet.answer(answer);
        Ok(())
    }

    /// Memory for an answer, from the same budget as the bodies of requests.
    fn answer_room(&self) -> Room {
        let budget = self.relay.store.settings().limits.body_budget_mb;
        self.relay.guests.room(&self.turn.0, budget)
    }
}
