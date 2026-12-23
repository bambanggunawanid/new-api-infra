//! The order of work for one request (20-relay.md 5.3): who asks, how much, the body, the provider, the most it can cost,
//! the hold. After that the [`Exchange`] takes over.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use axum::body::Body;
use blance_accounts::KeyProblem;
use blance_common::{Id, Network, Req};
use blance_shapes::{Code, Notice};
use blance_store::refusals;
use blance_wire::{Dialect, Endpoint};
use http::{HeaderMap, Response};
use tokio::sync::OwnedSemaphorePermit;
use tokio::time::Instant;

use crate::admit::{Caller, Found, Known, Upload, discard, find, read};
use crate::door::{answers, shown_ip, waits_for_us};
use crate::exchange::{Exchange, Start};
use crate::headers::{self, client_name};
use crate::numbers::{Times, micros};
use crate::plan::{Draft, Plan, Size};
use crate::relay::Relay;
use crate::reserve::{Asked, NotHeld};
use crate::route::{self, Choice};
use crate::words::{self, Deny};

/// Larger bodies are converted outside of the threads that serve everybody.
const LARGE: usize = 128 << 10;

/// One request at the door, without its body.
pub(crate) struct Visit {
    pub id: Id<Req>,
    pub endpoint: Endpoint,
    pub dialect: Dialect,
    pub began: Instant,
    pub login: Login,
    pub wants_receipt: bool,
    pub query: Option<String>,
    pub headers: HeaderMap,
    pub network: Network,
}

/// One of the requests that this server works on at the same time.
pub(crate) struct InFlight {
    _permit: OwnedSemaphorePermit,
}

impl InFlight {
    fn new(permit: OwnedSemaphorePermit) -> Self {
        metrics::gauge!("in_flight").increment(1.0);
        Self { _permit: permit }
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        metrics::gauge!("in_flight").decrement(1.0);
    }
}

/// What the headers say about the key.
pub(crate) enum Login {
    Known(Known),
    Wrong(KeyProblem),
}

/// What is known about a request that may be refused, for the list of refusals.
#[derive(Default)]
pub(crate) struct Trail {
    pub caller: Option<Box<Caller>>,
    model: String,
    tokens: Option<u64>,
    limit: Option<u64>,
}

impl Relay {
    /// Works on a request that lets a model work.
    pub(crate) async fn generate(self: Arc<Self>, visit: Visit, body: Body) -> Response<Body> {
        let (mut trail, mut body) = (Trail::default(), Some(body));
        let (id, dialect) = (visit.id, visit.dialect);
        let start = match self.places.clone().try_acquire_owned() {
            Ok(permit) => Box::pin(self.admit(&visit, &mut body, InFlight::new(permit), &mut trail)).await,
            Err(_) => Err(Deny::plain(Code::Busy).after(1)),
        };
        let answer = match start {
            Ok(start) => Exchange::begin(self, start).await,
            Err(deny) => {
                self.refuse(&visit, &trail, &deny);
                // The rest of the body is read and thrown away, or the client would not get to read our answer. A client
                // that waits for a word before it sends anything has nothing on the way.
                if let Some(body) = body.take().filter(|_| !waits_for_us(&visit.headers)) {
                    self.tasks.spawn(discard(body, self.timer.clone()));
                }
                return answers::error(&deny.error, dialect, id);
            }
        };
        answer.unwrap_or_else(|| answers::error(&Deny::plain(Code::Internal).error, dialect, id))
    }

    async fn admit(
        self: &Arc<Self>,
        visit: &Visit,
        body: &mut Option<Body>,
        permit: InFlight,
        trail: &mut Trail,
    ) -> Result<Start, Deny> {
        let mut times = Times::default();
        let caller = self.know(visit, false, trail).await?;
        let limits = self.store.settings().limits.clone();
        let turn = self.guests.enter(&caller, &limits, self.store.now())?;
        times.auth = self.timer.now().saturating_duration_since(visit.began);

        let begun = self.timer.now();
        let room = self.guests.room(&turn.0, limits.body_budget_mb);
        let body = body.take().unwrap_or_default();
        let upload = read(visit.endpoint, &visit.headers, body, &turn.0, &self.scanners, room, &self.timer).await?;
        let arrived = self.timer.now();
        times.body = arrived.saturating_duration_since(begun);
        trail.model.clone_from(&upload.scan.model);
        trail.limit = upload.scan.limit;
        self.note_unknown_fields(&upload);

        let catalogue = self.store.catalogue();
        let (model, price) = route::model(&catalogue, &caller, &upload.scan.model, self.store.now())?;
        let choices = route::choose(
            &catalogue,
            &self.providers,
            &caller,
            model,
            visit.endpoint,
            upload.scan.tied_to_provider,
            arrived,
        )?;
        let vault = self.store.vault();
        let facts = (&*caller, &upload, &*vault);
        let plan = Plan::new(visit.endpoint, &catalogue, (model, price), choices.way, facts);
        let asked = Asked {
            id: visit.id,
            caller: &caller,
            guest: &turn.0,
            headers: &visit.headers,
            streamed: upload.scan.stream,
            ip: shown_ip(visit.network.ip),
            client: client_name(&visit.network.user_agent),
        };
        let (mut plan, mut upload, mut refused) = (plan, upload, Deny::plain(Code::ModelUnavailable));
        for (chosen, choice) in choices.list.iter().enumerate() {
            let (draft, size);
            (plan, upload, draft, size) = self.draft(plan, upload, choice).await?;
            trail.tokens = Some(size.input);
            trail.limit = Some(size.asked).filter(|asked| *asked > 0);
            let profile = match self.profile(caller.user, choice).await {
                Ok(profile) => profile,
                Err(deny) => {
                    refused = deny;
                    continue;
                }
            };
            let work = (&plan, &upload, &draft);
            match self.hold(&asked, work, (model.id, &size, choice), profile.as_deref()).await {
                Ok(held) => {
                    times.reserve = self.timer.now().saturating_duration_since(arrived);
                    times.own = (times.auth + upload.worked + times.reserve).saturating_sub(held.counting);
                    self.numbers.sent(&times);
                    let wants_receipt = visit.wants_receipt;
                    return Ok(Start {
                        id: visit.id,
                        endpoint: visit.endpoint,
                        dialect: visit.dialect,
                        client: visit.headers.clone(),
                        query: visit.query.clone(),
                        caller,
                        plan,
                        upload,
                        draft,
                        choices: choices.list,
                        chosen,
                        profile,
                        held,
                        turn,
                        permit,
                        is_limit_changed: size.is_changed,
                        wants_receipt,
                        times,
                        began: visit.began,
                        arrived,
                    });
                }
                Err(NotHeld::Elsewhere(_)) if upload.scan.tied_to_provider => return Err(route::wait_for_it(30)),
                Err(NotHeld::Elsewhere(deny)) => refused = deny,
                Err(NotHeld::No(deny)) => return Err(deny),
            }
        }
        Err(refused)
    }

    /// Finds out who asks. `is_free`: neither credit nor cap matter.
    pub(crate) async fn know(&self, visit: &Visit, is_free: bool, trail: &mut Trail) -> Result<Box<Caller>, Deny> {
        let known = match &visit.login {
            Login::Known(known) => known.clone(),
            Login::Wrong(KeyProblem::Missing) => {
                return Err(Deny::with(Code::InvalidApiKey, KeyProblem::Missing.sentence()));
            }
            Login::Wrong(problem) => return Err(self.wrong_key(visit, problem.sentence())),
        };
        let network = visit.network.clone();
        let found = self.store.read(move |c| find(c, &known, &network, is_free)).await;
        let (caller, deny) = match found.map_err(|error| Deny::internal(&error))? {
            Found::Caller(caller) => {
                trail.caller = Some(caller.clone());
                return Ok(caller);
            }
            Found::Unknown => return Err(self.wrong_key(visit, KeyProblem::NotOurs.sentence())),
            Found::Refused(caller, refusal) => {
                let attempt = headers::number(&visit.headers, "x-stainless-retry-count");
                let attempt = attempt.map(|n| u32::try_from(n).unwrap_or(u32::MAX));
                let deny = words::refused(&refusal, caller.may_see_balance(), attempt, self.store.now());
                (caller, deny)
            }
            Found::WrongAddress(caller) => (caller, Deny::plain(Code::IpNotAllowed)),
            Found::WrongCountry(caller) => (caller, Deny::plain(Code::CountryNotSupported)),
        };
        trail.caller = Some(caller);
        Err(deny)
    }

    /// A key that does not exist. Whoever tries many has to wait; the right key is served all the same.
    fn wrong_key(&self, visit: &Visit, sentence: &str) -> Deny {
        let most = self.store.settings().limits.bad_keys_per_minute;
        match self.guests.wrong_key(&visit.network.net(), most, self.store.now()) {
            Some(wait) => words::too_many_wrong_keys(wait),
            None => Deny::with(Code::InvalidApiKey, sentence),
        }
    }

    /// Writes the body for a provider and measures it.
    async fn draft(&self, plan: Plan, upload: Upload, choice: &Choice) -> Result<(Plan, Upload, Draft, Size), Deny> {
        fn work(plan: Plan, upload: Upload, choice: &Choice) -> Result<(Plan, Upload, Draft, Size), Deny> {
            let model = plan.model().ok_or_else(|| Deny::plain(Code::ModelNotFound))?;
            let draft = plan.draft(&upload, model, choice)?;
            let size = plan.size(&upload, &draft, model, choice)?;
            Ok((plan, upload, draft, size))
        }
        if upload.bytes.len() <= LARGE || plan.way == route::Way::Native {
            return work(plan, upload, choice);
        }
        let permit = self.scanners.clone().acquire_owned().await.map_err(|error| Deny::internal(&error))?;
        let choice = choice.clone();
        let work = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            work(plan, upload, &choice)
        });
        work.await.map_err(|error| Deny::internal(&error))?
    }

    /// A field that this version does not know goes on to the provider, as the format asks for. It may cost money one day,
    /// so the operators hear of it, once a day at most: anybody can invent names.
    fn note_unknown_fields(self: &Arc<Self>, upload: &Upload) {
        let is_name = |name: &str| name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
        for name in upload.scan.unknown_fields(&upload.bytes) {
            metrics::counter!("unknown_fields_total").increment(1);
            let day = self.store.now().get() / 86_400_000;
            if name.len() <= 40 && is_name(&name) && self.unknown_field_told.swap(day, Ordering::Relaxed) != day {
                let what = format!(
                    "A customer sends the field '{name}', which this version does not know. It was passed on to the provider."
                );
                self.tell_operators(Notice::Oddity { what }, format!("field:{day}"));
            }
        }
    }

    /// Counts a refused request and writes its line in the log.
    fn refuse(&self, visit: &Visit, trail: &Trail, deny: &Deny) {
        let status = deny.error.status(visit.dialect);
        if let Some(caller) = &trail.caller {
            refusals::count(
                &self.store,
                &refusals::Refused {
                    user: caller.user,
                    key: caller.key,
                    key_id: caller.key_id,
                    code: deny.error.code,
                    http_status: status,
                    model: &trail.model,
                    request: visit.id,
                    tokens: trail.tokens,
                    limit: trail.limit,
                    needed: deny.needed,
                    left: deny.left,
                },
            );
        }
        // Only names from the catalogue: a customer's text does not belong into a log.
        let catalogue = self.store.catalogue();
        let model = catalogue.model(&trail.model).map_or("", |model| model.slug.as_str());
        tracing::info!(
            target: "request",
            request_id = %visit.id,
            user = trail.caller.as_ref().map(|caller| caller.user_id.to_string()),
            key = trail.caller.as_ref().map(|caller| caller.key_id.to_string()),
            model,
            status,
            state = "refused",
            code = deny.error.code.as_str(),
            total_us = micros(self.timer.now().saturating_duration_since(visit.began)),
        );
        metrics::counter!("requests_refused_total", "code" => deny.error.code.as_str()).increment(1);
    }
}
