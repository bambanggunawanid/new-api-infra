//! Asking a provider, and judging what it answers. A request is sent a second time only when the first provider certainly
//! did not accept it and the customer has heard nothing yet (20-relay.md 5.5).

use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use blance_common::Secret;
use blance_shapes::Code;
use blance_store::names::ProviderKeyState;
use blance_store::switches::{self, Asking};
use blance_wire::Endpoint;
use blance_wire::error::{Answer, ApiError, Judged, judge};
use bytes::Bytes;
use http::{HeaderMap, Method, Request, header};

use super::{Broken, Exchange};
use crate::headers::{self, Extra};
use crate::plan::Draft;
use crate::provider::{Arriving, Pieces, SendError};
use crate::relay::Relay;
use crate::route::{Choice, Way};
use crate::trouble::{Trial, first_words};

/// The first byte of a stream, and the whole of an answer in one piece, may take this long.
const FIRST_BYTE: Duration = Duration::from_secs(300);
const WHOLE_ANSWER: Duration = Duration::from_secs(900);
/// An error text is short.
const LARGEST_ERROR: usize = 256 << 10;
/// Before the same provider is asked again.
const BREATH: Duration = Duration::from_millis(300);

/// Where to go on after a failure.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Next {
    /// Another provider, or the same one.
    Anywhere,
    /// Only another provider: this one will say the same again.
    Elsewhere,
}

impl Relay {
    /// A key of this provider that works, as far as is known. Without those that have failed for this request.
    pub(crate) fn usable_key(&self, choice: &Choice, failed: &[i64]) -> Option<(i64, Secret<String>)> {
        // From the newest snapshot: a key may have been added or switched off a second ago.
        let catalogue = self.store.catalogue();
        let mut keys = catalogue.provider(choice.provider)?.keys.iter().filter(|key| {
            key.state == ProviderKeyState::On && !failed.contains(&key.id) && Some(key.id) != choice.options.profile_key
        });
        keys.find_map(|key| Some((key.id, key.secret.clone()?)))
    }
}

/// The path of a request at the provider.
const fn path(endpoint: Endpoint, way: Way) -> &'static str {
    match way {
        Way::Native => endpoint.path(),
        Way::ChatToMessages => Endpoint::Messages.path(),
        Way::MessagesToResponses => Endpoint::Responses.path(),
    }
}

impl Exchange {
    /// Asks until a provider accepts the request, or nobody is left to ask.
    pub(super) async fn find_answer(&mut self) -> Result<Arriving, Broken> {
        let mut may_ask_again = true;
        let mut failed_keys: Vec<i64> = Vec::new();
        loop {
            let choice = self.choice().clone();
            let Some((key_id, key)) = self.relay.usable_key(&choice, &failed_keys) else {
                tracing::error!(provider = choice.upstream.name, "a provider has no key that works");
                let error = ApiError::new(Code::ModelUnavailable, Code::ModelUnavailable.info().says).never_again();
                self.go_on(&mut may_ask_again, Next::Elsewhere, error).await?;
                continue;
            };
            let request = self.request(&choice, &key)?;
            self.sent_at = self.relay.timer.now();
            let patience = if self.asks_stream { FIRST_BYTE } else { WHOLE_ANSWER };
            let until = self.sent_at + patience;
            let upstream = choice.upstream.clone();
            let sent = self.wait(until, pin!(upstream.send(request))).await?;
            let (response, connect) = match sent {
                Ok(answer) => answer,
                Err(error) => {
                    self.relay.connection_lost(&choice.upstream, &error.to_string());
                    let told = ApiError::new(Code::ProviderUnreachable, Code::ProviderUnreachable.info().says);
                    // Only what certainly never left may be sent again: the provider may be working on it already.
                    let SendError::NoConnection(_) = error else { return Err(Broken::Failed(told)) };
                    self.go_on(&mut may_ask_again, Next::Anywhere, told).await?;
                    continue;
                }
            };
            choice.upstream.health.answered();
            self.times.connect_us = connect;
            self.times.upstream = self.relay.timer.now().saturating_duration_since(self.sent_at);
            let (head, mut body) = response.into_parts();
            let id = head.headers.get("request-id").or_else(|| head.headers.get("x-request-id"));
            self.upstream_id = id.and_then(|id| id.to_str().ok()).map(|id| id.chars().take(100).collect());
            if head.status.is_success() {
                self.is_accepted(&choice);
                return if is_promised(&head.headers, self.asks_stream) {
                    Ok(body)
                } else {
                    // A page of some proxy in between, for example. The customer must not get it.
                    let why = "a provider answered 200 with something else than was asked for";
                    tracing::error!(provider = choice.upstream.name, why);
                    Err(Broken::Failed(failed()))
                };
            }
            let status = head.status.as_u16();
            let end = until.min(self.relay.timer.now() + Duration::from_secs(10));
            let text = match self.wait(end, pin!(body.all(LARGEST_ERROR))).await {
                Ok(text) => text.unwrap_or_default(),
                Err(Broken::TooSlow) => Bytes::new(),
                Err(broken) => return Err(broken),
            };
            let should_retry = headers::should_retry(&head.headers);
            let answer = Answer {
                status,
                body: &text,
                retry_after: headers::number(&head.headers, "retry-after"),
                should_retry,
                model: &choice.model,
            };
            tracing::info!(
                request = %self.id, provider = choice.upstream.name, status, upstream_id = self.upstream_id,
                "a provider refused a request"
            );
            let may_repeat = should_retry != Some(false);
            match judge(&answer, &self.id.to_string()) {
                Judged::Request { status, body: Some(body), retry, error } if self.plan.way == Way::Native => {
                    return Err(Broken::Refused { status, body, retry, error });
                }
                Judged::Request { error, .. } => return Err(Broken::Failed(error)),
                Judged::Account(error) => {
                    self.relay.account_trouble(&choice.upstream, &first_words(&text));
                    self.go_on(&mut may_ask_again, Next::Elsewhere, error).await?;
                }
                Judged::Catalogue(error) => {
                    self.relay.unknown_model(&choice, &first_words(&text));
                    self.go_on(&mut may_ask_again, Next::Elsewhere, error).await?;
                }
                Judged::Credential(error) => {
                    if self.is_key_refused(&choice, key_id, error).await? {
                        failed_keys.push(key_id);
                    }
                }
                Judged::Busy(error) if status != 429 && may_repeat => {
                    self.go_on(&mut may_ask_again, Next::Anywhere, error).await?;
                }
                Judged::Failed(error) if status == 502 && may_repeat => {
                    self.go_on(&mut may_ask_again, Next::Anywhere, error).await?;
                }
                Judged::Busy(error) => return Err(Broken::Failed(error)),
                Judged::Failed(error) => {
                    if head.status.is_redirection() {
                        self.relay.redirected(&choice.upstream, status);
                    }
                    return Err(Broken::Failed(error));
                }
            }
        }
    }

    /// Writes the request for a provider.
    fn request(&mut self, choice: &Choice, key: &Secret<String>) -> Result<Request<Pieces>, Broken> {
        let internal = || Broken::Failed(ApiError::new(Code::Internal, Code::Internal.info().says));
        let Some((upload, draft)) = &self.upload else { return Err(internal()) };
        let body = self.plan.body(upload, draft, choice, self.reserved.limit);
        let wire = choice.upstream.wire();
        let extra = Extra {
            version: if let Draft::Converted(converted) = draft { converted.anthropic_version } else { None },
            count_thinking: self.may_think && choice.options.thinking_count,
            profile: self.profile.as_deref(),
        };
        let mut head = headers::outgoing(&self.client, self.plan.way, wire, &extra);
        headers::login(&mut head, wire, key.expose());
        head.insert(header::CONTENT_LENGTH, body.len().into());
        let mut url = choice.upstream.url(path(self.endpoint, self.plan.way));
        // `?beta=true` of Claude Code. A converted request goes somewhere else and takes nothing along.
        if self.plan.way == Way::Native
            && let Some(query) = &self.query
        {
            url.push('?');
            url.push_str(query);
        }
        self.is_sent = Arc::new(AtomicBool::new(false));
        let mut request = Request::builder()
            .method(Method::POST)
            .uri(url)
            .body(Pieces::from(body).telling(self.is_sent.clone()))
            .map_err(|_| internal())?;
        *request.headers_mut() = head;
        Ok(request)
    }

    /// Chooses who is asked next, or gives up with `error`.
    async fn go_on(&mut self, may_ask_again: &mut bool, next: Next, error: ApiError) -> Result<(), Broken> {
        // Nothing of the last attempt counts: it was not accepted.
        self.is_sent = Arc::default();
        if !std::mem::take(may_ask_again) || !self.outlet.is_waiting() {
            return Err(Broken::Failed(error));
        }
        if self.move_to_another().await {
            return Ok(());
        }
        if next == Next::Elsewhere {
            return Err(Broken::Failed(error));
        }
        let pause = self.relay.timer.clone();
        self.wait(self.end, pin!(pause.sleep(BREATH))).await
    }

    /// Goes to the next provider that may be asked now. `false`: there is none.
    async fn move_to_another(&mut self) -> bool {
        for at in self.chosen + 1..self.choices.len() {
            let next = self.choices[at].clone();
            // First the list, then the switches: one that is set in between finds this request there.
            self.place.moves_to(next.provider);
            if self.may_go_to(&next).await {
                tracing::info!(request = %self.id, provider = next.upstream.name, "a request goes to another provider");
                self.chosen = at;
                return true;
            }
        }
        self.place.moves_to(self.choice().provider);
        false
    }

    /// Prepares the request for another provider, if that one may serve it.
    async fn may_go_to(&mut self, next: &Choice) -> bool {
        let now = self.relay.timer.now();
        let Some(model) = self.plan.model() else { return false };
        let health = &next.upstream.health;
        if health.closed(now).is_some() || health.is_skipped(next.route, now) {
            return false;
        }
        // The switches were read for the first provider only.
        let asking = Asking {
            user: self.caller.user_id,
            key: self.caller.key_id,
            model: model.id,
            provider: Some(next.provider),
            country: self.caller.visitor,
        };
        let standing = self.relay.store.read(move |c| switches::standing(c, &asking)).await;
        let Ok(None) = standing else { return false };
        let Some((upload, draft)) = &mut self.upload else { return false };
        let Ok(new) = self.plan.draft(upload, model, next) else { return false };
        let Ok(profile) = self.relay.profile(self.caller.user, next).await else { return false };
        let now = self.relay.store.now();
        // The account may have used up its share of this provider's tokens.
        let Ok(booked) = self.turn.0.book(next.provider, &next.options, self.bound, now) else { return false };
        (*draft, self.profile, self.booked) = (new, profile, Some(booked));
        true
    }

    /// The provider said 401, 402 or 403. Whether that is about our key or about the request is found out by trying the
    /// key. `true`: it was the key, and another one is left.
    async fn is_key_refused(&mut self, choice: &Choice, key_id: i64, error: ApiError) -> Result<bool, Broken> {
        let catalogue = self.relay.store.catalogue();
        let unavailable = || Broken::Failed(ApiError::new(Code::ModelUnavailable, Code::ModelUnavailable.info().says));
        let Some(provider) = catalogue.provider(choice.provider) else { return Err(unavailable()) };
        let Some(key) = provider.keys.iter().find(|key| key.id == key_id) else { return Err(unavailable()) };
        let relay = self.relay.clone();
        let trial = self.wait(self.end, pin!(relay.try_key(&choice.upstream, key))).await?;
        match trial {
            // The key is fine: this customer's request was refused.
            Trial::Works => {
                self.relay.mark_account(self.caller.user);
                Err(Broken::Failed(error))
            }
            Trial::Refused(why) => {
                self.is_sent = Arc::default();
                self.relay.key_failed(provider, &choice.options, key_id, &why).await;
                // Without another key the next round looks for another provider.
                if self.outlet.is_waiting() { Ok(true) } else { Err(unavailable()) }
            }
            Trial::Unclear(why) => {
                tracing::warn!(provider = choice.upstream.name, why, "a provider key could not be tried");
                Err(unavailable())
            }
        }
    }

    /// The provider has taken the request: its account works again.
    fn is_accepted(&self, choice: &Choice) {
        if choice.upstream.health.passed(self.relay.store.now()) {
            let notice = blance_shapes::Notice::ProviderBack { provider: choice.upstream.name.clone(), minutes: 0 };
            let dedupe = format!("account-back:{}:{}", choice.provider.0, self.relay.store.now().get() / 60_000);
            self.relay.tell_operators(notice, dedupe);
        }
        self.relay.numbers.first_byte(choice.provider, self.times.upstream);
    }
}

pub(super) fn failed() -> ApiError {
    ApiError::new(Code::ProviderUnreachable, Code::ProviderUnreachable.info().says)
}

/// Whether the answer has the form that was asked for.
fn is_promised(headers: &HeaderMap, stream: bool) -> bool {
    let kind = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let kind = kind.split(';').next().unwrap_or_default().trim();
    let wanted = if stream { "text/event-stream" } else { "application/json" };
    kind.eq_ignore_ascii_case(wanted)
}
