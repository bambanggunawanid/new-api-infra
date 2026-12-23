//! `GET /api/v1/live`: what happens in the account, while it happens (60-clients.md 7.7, 35-security.md 5).

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::http::{HeaderValue, header};
use axum::response::Response;
use blance_accounts::StreamSeat;
use blance_shapes::{Live, Scope};
use blance_store::live::Listener;
use futures_util::stream;
use tokio::time::{Instant, Interval, MissedTickBehavior, interval_at};

use crate::answer::{Answer, Refusal};
use crate::door::Caller;

/// A program that lost the connection comes back after a second.
const HELLO: Bytes = Bytes::from_static(b"retry: 1000\n: connected\n\n");
const STILL_HERE: Bytes = Bytes::from_static(b": still here\n\n");

/// An open stream. It owns everything, so when the program goes, all of it goes.
struct Stream {
    caller: Caller,
    seat: StreamSeat,
    events: Listener,
    keep_alive: Interval,
    until: Instant,
    has_begun: bool,
}

pub(crate) async fn listen(caller: Caller) -> Answer {
    let (api, grant) = (&caller.api, &caller.grant);
    let seat = api.accounts.open_stream(&grant.customer, grant.holder.id()).await?;
    // The token was good a moment ago. From now on a signal says when it ends, so nothing is missed in between.
    if !api.accounts.token_lives(grant).await? {
        return Err(Refusal::new(blance_shapes::Code::TokenInvalid));
    }
    // What is there already the program reads from the other addresses, once it is connected.
    let (_, events) = api.store.listen(grant.customer.user).await?;
    let (pace, now) = (api.config.pace, Instant::now());
    let mut keep_alive = interval_at(now + pace.keep_alive, pace.keep_alive);
    keep_alive.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let open = Stream { until: now + pace.longest_stream, has_begun: false, caller, seat, events, keep_alive };
    let body = stream::unfold(open, async |mut open| {
        let piece = open.next().await?;
        Some((Ok::<_, std::convert::Infallible>(piece), open))
    });
    let mut answer = Response::new(Body::from_stream(body));
    let headers = answer.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    // Our own proxy must not collect it.
    headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
    Ok(answer)
}

impl Stream {
    /// The next piece. `None`: it is over, and the program connects again.
    async fn next(&mut self) -> Option<Bytes> {
        if !std::mem::replace(&mut self.has_begun, true) {
            return Some(HELLO);
        }
        loop {
            tokio::select! {
                // The end comes before everything that is waiting at the same moment.
                biased;
                () = tokio::time::sleep_until(self.until) => return None,
                () = self.seat.called() => {
                    if !self.is_allowed().await {
                        return None;
                    }
                }
                _ = self.keep_alive.tick() => return self.is_allowed().await.then_some(STILL_HERE),
                event = self.events.next() => {
                    let event = event?;
                    // `called` has to read the signal first, and an event can be faster. It was told the token's end
                    // before anything that came after it, so asking now is enough.
                    if self.seat.was_called().await && !self.is_allowed().await {
                        return None;
                    }
                    if let Some(piece) = self.write(&event) {
                        return Some(piece);
                    }
                }
            }
        }
    }

    /// Whether the token still opens the stream. When that cannot be found out, the program has to ask again.
    async fn is_allowed(&self) -> bool {
        self.caller.api.accounts.token_lives(&self.caller.grant).await.unwrap_or(false)
    }

    /// `None`: this token may not hear it.
    fn write(&self, event: &Arc<Live>) -> Option<Bytes> {
        let is_about_a_key = matches!(**event, Live::KeyState { .. } | Live::KeyDeleted { .. });
        if is_about_a_key && !self.caller.grant.scopes.contains(&Scope::KeysRead) {
            return None;
        }
        let data = serde_json::to_string(&**event).ok()?;
        Some(format!("event: {}\ndata: {data}\n\n", event.name()).into())
    }
}
