//! One request from its reservation to its settlement. It runs as a task of its own, because it outlives the customer's
//! connection: when somebody leaves, the numbers for the charge may still be on their way.
//!
//! ```text
//! attempt    ask a provider, judge what it says, perhaps ask another one
//! stream     events pass as they come      │ wait: signs of life, stops, a customer who leaves, time limits
//! collect    one JSON text                 │ hold: the held credit follows the size of the input
//! settle     what it cost, and what the customer hears instead of an answer
//! ```

mod attempt;
mod collect;
mod customer;
mod eyes;
mod hold;
mod outlet;
mod settle;
mod stream;
mod wait;
mod whole;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::body::Body;
use blance_common::{Id, Ms, Req};
use blance_shapes::Code;
use blance_store::Settling;
use blance_store::ledger::{Reserved, Settled};
use blance_wire::bound;
use blance_wire::error::ApiError;
use blance_wire::{Dialect, Endpoint};
use bytes::Bytes;
use http::{HeaderMap, Response};
use tokio::sync::watch;
use tokio::time::Instant;

use crate::admit::{Booked, Caller, Turn, Upload};
use crate::flow::InFlight;
use crate::numbers::Times;
use crate::plan::{Draft, Plan};
use crate::provider::Arriving;
use crate::relay::Relay;
use crate::reserve::Held;
use crate::route::Choice;
use crate::running::{Place, Why};
use crate::time::Alarm;

use eyes::{Eyes, Wanted};
use outlet::Outlet;
use settle::Outcome;
use wait::Over;

/// Without a word from the provider for this long, core begins the answer itself: the edge cuts silent requests at 125 s.
const BEGIN_ANYWAY: Duration = Duration::from_secs(90);
/// How long the head waits for the first event once the provider has said yes. Until the first event an answer can still be
/// refused with a proper status.
const HOLD_HEAD: Duration = Duration::from_secs(1);
/// The longest life of a request.
const LONGEST: Duration = Duration::from_secs(60 * 60);

/// Everything that a request brings to its exchange.
pub(crate) struct Start {
    pub id: Id<Req>,
    pub endpoint: Endpoint,
    pub dialect: Dialect,
    pub caller: Box<Caller>,
    pub client: HeaderMap,
    pub query: Option<String>,
    pub plan: Plan,
    pub upload: Upload,
    pub draft: Draft,
    pub choices: Vec<Choice>,
    /// Which of them holds the reservation.
    pub chosen: usize,
    pub profile: Option<String>,
    pub held: Held,
    pub turn: Turn,
    pub permit: InFlight,
    /// The client named no limit, or one that was changed.
    pub is_limit_changed: bool,
    pub wants_receipt: bool,
    pub times: Times,
    pub began: Instant,
    /// When the whole request had arrived.
    pub arrived: Instant,
}

/// Why an answer did not reach its normal end.
#[derive(Debug)]
enum Broken {
    /// Nobody takes the answer any more ([`Over`]), and what the charge needs is known or will not come.
    Over,
    /// The provider was silent for too long.
    TooSlow,
    /// The provider failed, or never answered.
    Failed(ApiError),
    /// The provider refused the request itself, in words that the customer may read.
    Refused { status: u16, body: Bytes, retry: Option<bool>, error: ApiError },
    /// The provider counted more input than the credit covers. It is settled already.
    TooExpensive(ApiError),
}

pub(crate) struct Exchange {
    relay: Arc<Relay>,
    id: Id<Req>,
    endpoint: Endpoint,
    dialect: Dialect,
    caller: Box<Caller>,
    client: HeaderMap,
    query: Option<String>,
    plan: Plan,
    /// Given back as soon as a provider has accepted the request.
    upload: Option<(Upload, Draft)>,
    choices: Vec<Choice>,
    chosen: usize,
    profile: Option<String>,

    hold: Option<blance_store::Running>,
    reserved: Reserved,
    place: Place,
    booked: Option<Booked>,
    bound: u64,
    own_input: u64,
    /// What the hold is lowered to where the provider says only at the end how much input it was.
    likely_input: u64,
    may_think: bool,
    turn: Turn,
    /// Given back with the last byte of the answer.
    permit: Option<InFlight>,

    /// The customer wants events.
    wants_stream: bool,
    /// The provider sends events: always, when the answer is converted.
    asks_stream: bool,
    outlet: Outlet,
    eyes: Eyes,
    /// Told in the head of the answer.
    limit_told: Option<u64>,
    ignored: Vec<String>,
    wants_receipt: bool,
    bytes_out: u64,

    stop: watch::Receiver<Option<Why>>,
    alarm: Alarm,
    times: Times,
    began: Instant,
    /// When the head is sent although nothing has come yet.
    begin_at: Instant,
    end: Instant,
    /// Nobody takes the answer any more.
    over: Option<Over>,
    last_out: Instant,
    sent_at: Instant,
    /// Whether the provider got anything of the request. The connection sets it when it takes the first byte.
    is_sent: Arc<AtomicBool>,
    is_input_followed: bool,
    first_byte: Option<(Instant, Ms)>,
    next_progress: Instant,
    upstream_id: Option<String>,
    /// What the customer has got; 0 until then.
    http_status: u16,
    /// The error the customer was told.
    told: Option<Code>,

    settling: Option<Settling>,
    outcome: Option<Outcome>,
    /// What the ledger has made of it.
    cost: Option<Settled>,
}

impl Exchange {
    /// Begins the exchange and returns the answer for the customer, once there is one. Dropping the future means that the
    /// customer has left; the exchange then ends by itself.
    pub fn begin(relay: Arc<Relay>, start: Start) -> impl Future<Output = Option<Response<Body>>> {
        let tasks = relay.tasks.clone();
        let (exchange, answer) = Self::new(relay, start);
        tasks.spawn_to_the_end(Box::pin(exchange.run()));
        async move { answer.await.ok() }
    }

    fn new(relay: Arc<Relay>, start: Start) -> (Self, tokio::sync::oneshot::Receiver<Response<Body>>) {
        let (outlet, answer) = Outlet::new();
        let scan = &start.upload.scan;
        let model = start.plan.model();
        let size = model.map(crate::plan::model_size);
        let own_input = size.map_or(0, |size| bound::own_input(scan, &size));
        let likely_input = match (start.held.counted, size) {
            (Some(counted), _) => counted,
            (None, Some(size)) if !start.caller.is_strict => bound::likely_input(scan, &size),
            // This account was underestimated before. While nobody has counted, the most that is possible stays held.
            (None, _) => start.held.bound,
        };
        let reserved = *start.held.hold;
        let is_limited = reserved.is_lowered() || start.is_limit_changed;
        let (now, stop) = (relay.timer.now(), start.held.place.listen());
        let exchange = Self {
            eyes: Eyes::new(Wanted {
                endpoint: start.endpoint,
                way: start.plan.way,
                model: scan.model.clone(),
                stream: scan.stream,
                include_usage: scan.include_usage,
                now: u64::try_from(relay.store.now().get() / 1_000).unwrap_or(0),
                thinking_apart: model.is_some_and(|m| m.has("thinking_apart")),
            }),
            id: start.id,
            endpoint: start.endpoint,
            dialect: start.dialect,
            own_input: start.held.counted.unwrap_or(own_input),
            likely_input,
            may_think: model.is_some_and(|m| crate::plan::may_think(m, scan.reasoning)),
            wants_stream: scan.stream,
            asks_stream: scan.stream || start.plan.way != crate::route::Way::Native,
            ignored: start.plan.ignored(&start.upload, &start.draft, &start.choices[start.chosen]),
            limit_told: is_limited.then_some(reserved.limit).filter(|_| start.endpoint != Endpoint::Embeddings),
            caller: start.caller,
            client: start.client,
            query: start.query,
            plan: start.plan,
            upload: Some((start.upload, start.draft)),
            choices: start.choices,
            chosen: start.chosen,
            profile: start.profile,
            reserved,
            hold: Some(start.held.hold),
            place: start.held.place,
            booked: Some(start.held.booked),
            bound: start.held.bound,
            turn: start.turn,
            permit: Some(start.permit),
            outlet,
            wants_receipt: start.wants_receipt,
            bytes_out: 0,
            stop,
            alarm: relay.timer.alarm(start.arrived + BEGIN_ANYWAY),
            times: start.times,
            began: start.began,
            begin_at: start.arrived + BEGIN_ANYWAY,
            end: start.began + LONGEST,
            over: None,
            last_out: now,
            sent_at: now,
            is_sent: Arc::default(),
            is_input_followed: false,
            first_byte: None,
            next_progress: now,
            upstream_id: None,
            http_status: 0,
            told: None,
            settling: None,
            outcome: None,
            cost: None,
            relay,
        };
        (exchange, answer)
    }

    /// The beginning and the end take their memory only while they last: a stream runs for minutes, and thousands run at
    /// the same time.
    async fn run(mut self) {
        let result = match Box::pin(self.find_answer()).await {
            Ok(answer) => self.serve(answer).await,
            Err(broken) => Err(broken),
        };
        Box::pin(self.close(result)).await;
    }

    async fn serve(&mut self, mut answer: Arriving) -> Result<(), Broken> {
        // The provider has accepted it, so it will never be sent again.
        self.upload = None;
        self.query = None;
        // These still lie in the memory in which the customer's request arrived.
        self.client = HeaderMap::new();
        if self.asks_stream { self.stream(&mut answer).await } else { Box::pin(self.collect(&mut answer)).await }
    }

    fn choice(&self) -> &Choice {
        &self.choices[self.chosen]
    }

    fn is_sent(&self) -> bool {
        self.is_sent.load(Ordering::Relaxed)
    }

    /// Settles, tells the customer what is left to tell, and writes the request down.
    async fn close(&mut self, result: Result<(), Broken>) {
        if let Some(refusal) = self.settle_result(result) {
            self.tell(refusal);
        }
        self.end_answer().await;
        // The answer is over. When the database cannot store anything the settlement waits, and a server that stops must
        // not take that for an answer that still runs: the store tries it again until it closes, and writes it down.
        self.permit = None;
        self.place.leave();
        self.write_down().await;
    }
}

impl Drop for Exchange {
    /// Whatever ends this without a word, a mistake of ours included: what is known counts, exactly once.
    fn drop(&mut self) {
        if self.hold.is_some() {
            self.settle(blance_wire::ending::Ending::Stopped, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How much a future needs that a function returns.
    fn size<A, F: Future>(_: fn(A) -> F) -> usize {
        size_of::<F>()
    }

    #[test]
    fn a_running_stream_needs_little_memory_of_its_own() {
        let (own, all) = (size_of::<Exchange>(), size(Exchange::run));
        assert!(all <= 5_000, "{own} bytes of facts, {all} with the work");
    }
}
