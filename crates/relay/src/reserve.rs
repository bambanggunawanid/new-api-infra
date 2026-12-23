//! Bounding the input, asking the provider's free counter where that helps, and holding the credit (20-relay.md 5.4,
//! 10-money.md 3.2).

use std::sync::Arc;
use std::time::Duration;

use blance_common::{Id, ModelId, Req};
use blance_money::{Grant, Micros, grant};
use blance_shapes::{Code, Endpoint as Name};
use blance_store::Admitted;
use blance_store::ledger::{Refusal, Reserve, Short, worst_case};
use blance_wire::error::{Answer, Judged, judge};
use blance_wire::{Endpoint, bound, usage};
use http::HeaderMap;

use crate::admit::{Booked, Caller, Guest, Upload};
use crate::headers::{self, Extra};
use crate::plan::{Draft, Plan, Size, model_size};
use crate::relay::Relay;
use crate::route::{Choice, Way};
use crate::running::{Place, What};
use crate::words::{self, Deny};

/// Below this many output tokens it is worth asking the provider for the real size of the input.
const WORTH_COUNTING: u64 = 16_384;

/// Credit is held, and the request may be sent.
pub(crate) struct Held {
    pub hold: blance_store::Running,
    pub place: Place,
    pub booked: Booked,
    /// The provider's own count of the input, when one was made.
    pub counted: Option<u64>,
    /// The most input it can have.
    pub bound: u64,
    /// How long the provider's counter took. That is not our time.
    pub counting: Duration,
}

/// Why no credit is held.
pub(crate) enum NotHeld {
    /// This provider may not be asked now. Another one may.
    Elsewhere(Deny),
    No(Deny),
}

impl From<Deny> for NotHeld {
    fn from(deny: Deny) -> Self {
        Self::No(deny)
    }
}

/// Who asks for what, for the row of the request.
pub(crate) struct Asked<'a> {
    pub id: Id<Req>,
    pub caller: &'a Caller,
    pub guest: &'a Arc<Guest>,
    pub headers: &'a HeaderMap,
    pub streamed: bool,
    pub ip: String,
    pub client: Option<String>,
}

const fn name(endpoint: Endpoint) -> Name {
    match endpoint {
        Endpoint::Messages | Endpoint::CountTokens => Name::Messages,
        Endpoint::Chat => Name::Chat,
        Endpoint::Responses => Name::Responses,
        Endpoint::Embeddings => Name::Embeddings,
    }
}

impl Relay {
    /// Bounds a request, counts it if that is needed, and holds the most it can cost.
    pub(crate) async fn hold(
        &self,
        asked: &Asked<'_>,
        (plan, upload, draft): (&Plan, &Upload, &Draft),
        (model, size, choice): (ModelId, &Size, &Choice),
        profile: Option<&str>,
    ) -> Result<Held, NotHeld> {
        let (caller, price) = (asked.caller, &plan.price.price);
        let sizes = plan.model().map(model_size).ok_or_else(|| Deny::plain(Code::Internal))?;
        let id = asked.id.to_string();
        let count = || self.count((plan, upload, draft), choice, (asked.headers, &id), profile);
        let (mut input, mut counted, mut counting) = (size.input, None, Duration::ZERO);
        let began = || self.timer.now();
        let ask = |input: u64| worst_case(price, input, size.cache, size.asked, size.thinking);
        // Not even the smallest input could be paid for: then a count changes nothing.
        let smallest = size.input.min(1_024);
        let is_hopeless = |left: Micros| {
            let least = ask(smallest);
            left < least.input.saturating_add(Micros::of_tokens(least.floor, least.output_rate))
        };
        if size.is_countable && (size.has_files || caller.is_strict) {
            // A page can hide a million characters, and this account was already underestimated once.
            let start = began();
            let tokens = count().await?;
            counting += began().saturating_duration_since(start);
            (input, counted) = (bound::from_count(tokens, &sizes), Some(tokens));
        } else if size.is_countable && !is_hopeless(caller.left) {
            let enough = match grant(caller.left, &ask(input)) {
                Grant::Yes { output, .. } => output >= size.asked.min(WORTH_COUNTING),
                Grant::No { .. } => false,
            };
            let start = began();
            if !enough && let Ok(tokens) = count().await {
                (input, counted) = (bound::from_count(tokens, &sizes).min(input), Some(tokens));
            }
            counting += began().saturating_duration_since(start);
        }
        loop {
            let refused = match self.hold_now(asked, plan, (model, choice), ask(input), input).await? {
                Ok((hold, place, booked)) => return Ok(Held { hold, place, booked, counted, bound: input, counting }),
                Err(refusal) => refusal,
            };
            // What was left a moment ago is gone. The real size may still fit.
            let start = began();
            if let Refusal::Short(Short { left, cut_at: None, .. }) = refused
                && size.is_countable
                && counted.is_none()
                && !is_hopeless(left)
                && let Ok(tokens) = count().await
            {
                counting += began().saturating_duration_since(start);
                (input, counted) = (bound::from_count(tokens, &sizes).min(input), Some(tokens));
                continue;
            }
            let attempt = headers::number(asked.headers, "x-stainless-retry-count");
            let attempt = attempt.map(|n| u32::try_from(n).unwrap_or(u32::MAX));
            let deny = words::refused(&refused, caller.may_see_balance(), attempt, self.store.now());
            return Err(match &refused {
                Refusal::Switched(switch) if switch.target.code() == Code::ModelUnavailable => NotHeld::Elsewhere(deny),
                _ => NotHeld::No(deny),
            });
        }
    }

    async fn hold_now(
        &self,
        asked: &Asked<'_>,
        plan: &Plan,
        (model, choice): (ModelId, &Choice),
        ask: blance_money::Ask,
        bound: u64,
    ) -> Result<Result<(blance_store::Running, Place, Booked), Refusal>, Deny> {
        let caller = asked.caller;
        let booked = asked.guest.book(choice.provider, &choice.options, bound, self.store.now())?;
        let slot = self.store.slot().ok_or_else(|| Deny::plain(Code::Busy).after(1))?;
        let what = What {
            user: caller.user_id,
            key: caller.key_id,
            model,
            provider: choice.provider,
            country: caller.visitor,
        };
        // In the list before the reservation is queued: a stop that comes in between finds it.
        let place = self.running.enter(asked.id, what);
        let reserve = Reserve {
            id: asked.id,
            key: caller.key,
            model,
            provider: choice.provider,
            price: plan.price.id,
            endpoint: name(plan.endpoint),
            streamed: asked.streamed,
            ask,
            country: caller.visitor,
            ip: Some(asked.ip.clone()),
            client: asked.client.clone(),
        };
        match self.store.reserve(slot, reserve).await.map_err(|error| Deny::internal(&error))? {
            Admitted::Running(hold) => {
                place.is_reserved(hold.request);
                Ok(Ok((hold, place, booked)))
            }
            Admitted::Refused(refusal) => Ok(Err(refusal)),
        }
    }

    /// Asks the provider how many tokens the input has. Free, and nothing of it is stored there.
    async fn count(
        &self,
        (plan, upload, draft): (&Plan, &Upload, &Draft),
        choice: &Choice,
        (client, id): (&HeaderMap, &str),
        profile: Option<&str>,
    ) -> Result<u64, Deny> {
        let unavailable = || Deny::plain(Code::ModelUnavailable);
        self.guests
            .may_count_at(choice.provider, &choice.options, self.store.now())
            .map_err(|wait| unavailable().after(wait))?;
        let (path, body) = plan.count_body(upload, draft, choice).ok_or_else(unavailable)?;
        let wire = choice.upstream.wire();
        let version = if let Draft::Converted(converted) = draft { converted.anthropic_version } else { None };
        let extra = Extra { version, count_thinking: false, profile };
        let mut head = headers::outgoing(client, plan.way, wire, &extra);
        if plan.way != Way::Native {
            head.insert(http::header::ACCEPT, http::HeaderValue::from_static("application/json"));
        }
        let key = self.usable_key(choice, &[]).ok_or_else(unavailable)?;
        let question = (http::Method::POST, path);
        let said = self.ask(&choice.upstream, question, head, Some(key.1.expose()), body.into()).await;
        let said = said.map_err(|_| unavailable())?;
        if said.status.is_success() {
            return usage::read_count(&said.body).ok_or_else(unavailable);
        }
        let answer = Answer {
            status: said.status.as_u16(),
            body: &said.body,
            retry_after: headers::number(&said.headers, "retry-after"),
            should_retry: headers::should_retry(&said.headers),
            model: &choice.model,
        };
        // What the counter refuses, the model would refuse as well.
        match judge(&answer, id) {
            Judged::Request { error, .. } => Err(error.into()),
            _ => Err(unavailable()),
        }
    }
}
