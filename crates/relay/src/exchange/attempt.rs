//! Asking a provider, and judging what it answers. A request is sent a second time only when the first provider certainly
//! did not accept it and the customer has heard nothing yet (20-relay.md 5.5).

use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use blance_common::Secret;
use blance_shapes::Code;
use blance_store::switches::{self, Asking};
use blance_wire::Endpoint;
use blance_wire::error::{ApiError, Judged};
use bytes::Bytes;
use http::{HeaderMap, Method, Request, header};

use super::{Broken, Exchange};
use crate::ask::{Said, Trial};
use crate::headers::{self, Extra};
use crate::plan::Draft;
use crate::provider::{Arriving, Pieces, SendError};
use crate::route::{Choice, Way};
use crate::trouble::Sent;
use crate::words::usual;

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

/// How often a request has been tried.
#[derive(Default)]
struct Tries {
    /// There was a second attempt, and there is no third.
    were_two: bool,
    /// Keys of providers that were refused.
    failed_keys: Vec<i64>,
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
        let mut tries = Tries::default();
        loop {
            let choice = self.choice().clone();
            let Some((key_id, key)) = self.relay.usable_key(&choice, &tries.failed_keys) else {
                tracing::error!(provider = choice.upstream.name, "a provider has no key that works");
                let error = usual(Code::ModelUnavailable).never_again();
                self.go_on(&mut tries, Next::Elsewhere, error).await?;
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
                    // Only what certainly never left may be sent again: the provider may be working on it already.
                    let SendError::NoConnection(_) = error else { return Err(Broken::Failed(failed())) };
                    self.go_on(&mut tries, Next::Anywhere, failed()).await?;
                    continue;
                }
            };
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
            let end = until.min(self.relay.timer.now() + Duration::from_secs(10));
            let body = match self.wait(end, pin!(body.all(LARGEST_ERROR))).await {
                Ok(text) => text.unwrap_or_default(),
                Err(Broken::TooSlow) => Bytes::new(),
                Err(broken) => return Err(broken),
            };
            let said = Said { status: head.status, headers: head.headers, body };
            tracing::info!(
                request = %self.id, provider = choice.upstream.name, status = said.status.as_u16(),
                upstream_id = self.upstream_id, "a provider refused a request"
            );
            self.after_refusal(&mut tries, &choice, key_id, &said).await?;
        }
    }

    /// Finds out what a refusal is about and does what follows from it. `Ok`: the request may be tried again.
    async fn after_refusal(&mut self, tries: &mut Tries, choice: &Choice, key: i64, said: &Said) -> Result<(), Broken> {
        let status = said.status.as_u16();
        let may_repeat = headers::should_retry(&said.headers) != Some(false);
        let (relay, id) = (self.relay.clone(), self.id.to_string());
        match self.wait(self.end, pin!(relay.judged(said, choice, &id))).await? {
            Judged::Request { status, body: Some(body), retry, error } if self.plan.way == Way::Native => {
                Err(Broken::Refused { status, body, retry, error })
            }
            Judged::Request { error, .. } => Err(Broken::Failed(error)),
            Judged::Account { error, sign } => {
                let body = self.upload.as_ref().map_or(&[][..], |(upload, _)| &upload.bytes);
                let sent = Sent { headers: &self.client, query: self.query.as_deref(), body };
                relay.account_refused(&choice.upstream, sign, &said.first_words(), &sent);
                self.go_on(tries, Next::Elsewhere, error).await
            }
            Judged::Catalogue { error, .. } => {
                relay.unknown_model(choice, &said.first_words());
                self.go_on(tries, Next::Elsewhere, error).await
            }
            Judged::Credential(error) => {
                let unavailable = usual(Code::ModelUnavailable);
                match self.wait(self.end, pin!(relay.try_refused_key(choice, key))).await? {
                    Trial::Works if status == 402 => {
                        relay.not_paid(&choice.upstream, &said.first_words());
                        self.go_on(tries, Next::Elsewhere, unavailable.never_again()).await
                    }
                    // The key is fine: this customer's request was refused.
                    Trial::Works => {
                        relay.mark_account(self.caller.user);
                        Err(Broken::Failed(error))
                    }
                    // Another key takes it. Without one the next round looks for another provider.
                    Trial::Refused(_) if self.outlet.is_waiting() => {
                        self.is_sent = Arc::default();
                        tries.failed_keys.push(key);
                        Ok(())
                    }
                    Trial::Refused(_) => Err(Broken::Failed(unavailable)),
                    Trial::Unclear(why) => {
                        tracing::warn!(provider = choice.upstream.name, why, "a provider key could not be tried");
                        Err(Broken::Failed(unavailable))
                    }
                }
            }
            Judged::Busy(error) if status != 429 && may_repeat => self.go_on(tries, Next::Anywhere, error).await,
            Judged::Failed(error) if status == 502 && may_repeat => self.go_on(tries, Next::Anywhere, error).await,
            Judged::Busy(error) => Err(Broken::Failed(error)),
            Judged::Failed(error) => {
                if said.status.is_redirection() {
                    relay.redirected(&choice.upstream, status);
                }
                Err(Broken::Failed(error))
            }
        }
    }

    /// Writes the request for a provider.
    fn request(&mut self, choice: &Choice, key: &Secret<String>) -> Result<Request<Pieces>, Broken> {
        let internal = || Broken::Failed(usual(Code::Internal));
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
    async fn go_on(&mut self, tries: &mut Tries, next: Next, error: ApiError) -> Result<(), Broken> {
        // Nothing of the last attempt counts: it was not accepted.
        self.is_sent = Arc::default();
        if std::mem::replace(&mut tries.were_two, true) || !self.outlet.is_waiting() {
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
        let Some(model) = self.plan.model() else { return false };
        let health = &next.upstream.health;
        if health.closed().is_some() || health.is_skipped(next.route) {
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

    /// The provider has taken the request: its account works again.
    fn is_accepted(&self, choice: &Choice) {
        if choice.upstream.health.passed() {
            let notice = blance_shapes::Notice::ProviderBack { provider: choice.upstream.name.clone(), minutes: 0 };
            let dedupe = format!("account-back:{}:{}", choice.provider.0, self.relay.store.now().get() / 60_000);
            self.relay.tell_operators(notice, dedupe);
        }
        self.relay.numbers.first_byte(choice.provider, self.times.upstream);
    }
}

/// The provider was not reached, or gave no answer that could be used.
pub(super) fn failed() -> ApiError {
    usual(Code::ProviderUnreachable)
}

/// Whether the answer has the form that was asked for.
fn is_promised(headers: &HeaderMap, stream: bool) -> bool {
    let kind = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let kind = kind.split(';').next().unwrap_or_default().trim();
    let wanted = if stream { "text/event-stream" } else { "application/json" };
    kind.eq_ignore_ascii_case(wanted)
}
