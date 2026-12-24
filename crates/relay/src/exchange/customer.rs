//! What the customer of a request gets to hear: the head, bytes, signs of life, the end, and what went wrong.

use std::pin::pin;
use std::time::Duration;

use blance_wire::error::{error_frames, ping_frame};
use bytes::Bytes;
use http::{HeaderMap, Response, header};
use tokio::time::Instant;

use super::outlet::Outlet;
use super::settle::Refusal;
use super::{Broken, Exchange};
use crate::door::answers;
use crate::headers;

/// A silent customer connection is told that somebody is still there.
pub(super) const SIGN_OF_LIFE: Duration = Duration::from_secs(15);
/// The time for a customer to take the last words of a broken answer.
const LAST_WORDS: Duration = Duration::from_secs(5);

impl Exchange {
    /// Tells the customer that somebody is still there, if it is time.
    pub(super) fn sign_of_life(&mut self, now: Instant) {
        if self.outlet.is_waiting() {
            if now < self.begin_at {
                return;
            }
            self.open();
        } else if now < self.last_out + SIGN_OF_LIFE {
            return;
        }
        let Outlet::Open(open) = &self.outlet else { return };
        let sign = if open.is_events {
            if !self.eyes.is_between_events() {
                // In the middle of an event nothing can be put in. The next one will do.
                self.last_out = now;
                return;
            }
            Bytes::from_static(ping_frame(self.dialect))
        } else {
            // JSON may begin with spaces.
            Bytes::from_static(b" ")
        };
        let length = sign.len() as u64;
        // Without room the customer has something to read anyway.
        if self.outlet.try_give(sign).is_ok() {
            self.bytes_out += length;
        }
        self.last_out = now;
    }

    /// Sends the status and the headers.
    pub(super) fn open(&mut self) {
        self.http_status = 200;
        let mut head = Response::new(());
        self.dress(head.headers_mut());
        let kind = if self.wants_stream { "text/event-stream; charset=utf-8" } else { "application/json" };
        headers::set(head.headers_mut(), "content-type", kind);
        // Nobody on the way may keep, pack or collect it.
        headers::set(head.headers_mut(), "cache-control", "no-store, no-transform");
        headers::set(head.headers_mut(), "x-accel-buffering", "no");
        self.outlet.open(head, self.wants_stream);
    }

    /// The headers that every good answer has.
    pub(super) fn dress(&self, out: &mut HeaderMap) {
        let ms = |time: Duration| time.as_secs_f64() * 1_000.0;
        let times = &self.times;
        let timing = format!(
            "auth;dur={:.1}, reserve;dur={:.1}, upstream;dur={:.0}",
            ms(times.auth),
            ms(times.reserve),
            ms(times.upstream)
        );
        headers::set(out, "server-timing", &timing);
        if let Some(limit) = self.limit_told {
            headers::set(out, "x-blance-max-tokens", &limit.to_string());
        }
        if !self.ignored.is_empty() {
            headers::set(out, "x-blance-ignored", &self.ignored.join(", "));
        }
    }

    /// Hands bytes to the customer, at the speed at which they are taken.
    pub(super) async fn give(&mut self, bytes: Bytes) -> Result<(), Broken> {
        if bytes.is_empty() {
            return Ok(());
        }
        if self.outlet.is_waiting() {
            self.open();
        }
        let length = bytes.len() as u64;
        if let Err(bytes) = self.outlet.try_give(bytes) {
            let Some(room) = self.outlet.room() else { return Ok(()) };
            let mut room = pin!(room);
            // A customer who takes nothing is cut off by the socket, and that ends this. So does a stop: what the provider
            // still says matters more than the place of this piece.
            while self.over.is_none() {
                if let Some(answer) = self.wait_a_little(self.end, room.as_mut()).await? {
                    if let Some(room) = answer {
                        room.give(bytes);
                    }
                    break;
                }
            }
        }
        if self.outlet.is_open() {
            self.bytes_out += length;
            self.last_out = self.relay.timer.now();
            if self.first_byte.is_none() {
                self.first_byte = Some((self.last_out, self.relay.store.now()));
            }
        }
        Ok(())
    }

    /// The answer is complete.
    pub(super) async fn end_answer(&mut self) {
        if self.outlet.try_end() {
            return;
        }
        if let Some(room) = self.outlet.room()
            && let Ok(Some(room)) = self.wait(self.end, pin!(room)).await
        {
            room.end();
        }
        self.outlet = Outlet::Done;
    }

    /// Tells the customer that the answer has failed: with a status as long as nothing was sent, else inside the stream, and
    /// never with the usual end of a good answer (PAR-272).
    pub(super) fn tell(&mut self, refusal: Refusal) {
        let Refusal { error, passed } = refusal;
        self.told = Some(error.code);
        match &self.outlet {
            Outlet::Waiting(_) => {
                let mut answer = match passed {
                    Some((status, body, retry)) => answers::passed_on(status, body, retry),
                    None => answers::error(&error, self.dialect, self.id),
                };
                headers::set(answer.headers_mut(), header::CACHE_CONTROL.as_str(), "no-store");
                self.http_status = answer.status().as_u16();
                self.bytes_out = http_body::Body::size_hint(answer.body()).exact().unwrap_or(0);
                self.outlet.answer(answer);
            }
            Outlet::Open(open) if open.is_events => {
                let frames = error_frames(self.dialect, &error, &self.id.to_string(), &self.eyes.last_response());
                self.bytes_out += frames.len() as u64;
                let (words, timer) = (self.outlet.last_words(frames), self.relay.timer.clone());
                self.relay.tasks.spawn_to_the_end(async move {
                    // A customer who does not read must not hold up a server that wants to stop.
                    timer.within(LAST_WORDS, words).await;
                });
            }
            // The status 200 is out, so an error text would pass for an answer. A broken connection does not.
            Outlet::Open(_) => self.outlet.abort(),
            Outlet::Gone | Outlet::Done => {}
        }
    }
}
