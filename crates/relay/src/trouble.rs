//! When a provider refuses us: keys that stopped working, trouble with the owner's account, models it does not know. One
//! customer must never be able to switch a provider off for everybody, so a refusal is only believed after the key itself
//! was tried (35-security.md 1).

use std::sync::{Arc, PoisonError};
use std::time::Duration;

use blance_common::{ProviderId, UserId};
use blance_shapes::Notice;
use blance_store::catalogue::{Provider, ProviderKey};
use blance_store::names::{ProviderKeyState, ProviderState};
use blance_store::{StoreError, Tx, outbox};
use bytes::Bytes;
use http::{HeaderMap, Method, Request, StatusCode};
use tokio::time::Instant;

use crate::headers::{self, Extra};
use crate::provider::{Options, Pieces, SendError, Upstream};
use crate::relay::Relay;
use crate::route::{Choice, Way};

/// One key is tried at most this often.
const TRY_AGAIN: Duration = Duration::from_secs(10);
/// An answer to one of our own small questions has this long.
const PATIENCE: Duration = Duration::from_secs(20);
/// And is never larger than this: lists of models can be long.
const LARGEST: usize = 8 << 20;

/// What came of trying a key.
#[derive(Clone, Debug)]
pub(crate) struct Tried {
    at: Instant,
    pub result: Trial,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Trial {
    /// The provider accepts it.
    Works,
    /// It does not. The text is the provider's, for the operator.
    Refused(String),
    /// Nobody knows: the provider was not reached, or has a problem of its own.
    Unclear(String),
}

/// An answer to one of our own questions.
#[derive(Debug)]
pub(crate) struct Said {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl Relay {
    /// Asks a provider something small and reads the whole answer. `path` begins with `/v1/`, or is a full address.
    pub(crate) async fn ask(
        &self,
        upstream: &Upstream,
        (method, path): (Method, &str),
        mut head: HeaderMap,
        key: Option<&str>,
        body: Pieces,
    ) -> Result<Said, SendError> {
        let wire = upstream.wire();
        if let Some(key) = key {
            headers::login(&mut head, wire, key);
        }
        let url = if path.starts_with("http") { path.to_owned() } else { upstream.url(path) };
        let mut request = Request::builder().method(method).uri(url);
        if body.len() > 0 {
            request = request.header(http::header::CONTENT_LENGTH, body.len());
        }
        let mut request = request.body(body).map_err(|error| SendError::Broken(error.to_string()))?;
        request.headers_mut().extend(head);
        let work = async {
            let (response, _) = upstream.send(request).await?;
            let (head, mut body) = response.into_parts();
            let body = body.all(LARGEST).await.map_err(|error| SendError::Broken(error.to_string()))?;
            Ok(Said { status: head.status, headers: head.headers, body })
        };
        let answer = self.timer.within(PATIENCE, work).await;
        let answer = answer.unwrap_or_else(|| Err(SendError::Broken("no answer within 20 seconds".to_owned())));
        match &answer {
            Ok(_) => upstream.health.answered(),
            Err(error) => self.connection_lost(upstream, &error.to_string()),
        }
        answer
    }

    /// Whether the provider accepts this key: it is asked for its list of models. Requests that fail at the same time
    /// share one trial.
    pub(crate) async fn try_key(&self, upstream: &Upstream, key: &ProviderKey) -> Trial {
        let place = {
            let mut tried = upstream.tried_keys.lock().unwrap_or_else(PoisonError::into_inner);
            tried.entry(key.id).or_insert_with(|| Arc::new(tokio::sync::Mutex::new(None))).clone()
        };
        let mut last = place.lock().await;
        if let Some(last) = last.as_ref()
            && self.timer.now().saturating_duration_since(last.at) < TRY_AGAIN
        {
            return last.result.clone();
        }
        let result = self.try_now(upstream, key).await;
        *last = Some(Tried { at: self.timer.now(), result: result.clone() });
        result
    }

    async fn try_now(&self, upstream: &Upstream, key: &ProviderKey) -> Trial {
        let Some(secret) = &key.secret else {
            return Trial::Refused("the key does not open; type it again".to_owned());
        };
        let wire = upstream.wire();
        let extra = Extra { version: None, count_thinking: false, profile: None };
        let head = headers::outgoing(&HeaderMap::new(), Way::Native, wire, &extra);
        let question = (Method::GET, "/v1/models");
        match self.ask(upstream, question, head, Some(secret.expose()), Pieces::default()).await {
            Ok(said) if said.status.is_success() => Trial::Works,
            Ok(said) if matches!(said.status.as_u16(), 401..=403) => {
                Trial::Refused(format!("HTTP {}: {}", said.status.as_u16(), first_words(&said.body)))
            }
            Ok(said) => Trial::Unclear(format!("HTTP {}", said.status.as_u16())),
            Err(error) => Trial::Unclear(error.to_string()),
        }
    }

    /// Notes a lost connection. Five in a row close the provider for a while.
    pub(crate) fn connection_lost(&self, upstream: &Upstream, why: &str) {
        tracing::warn!(provider = upstream.name, why, "a provider could not be reached");
        if upstream.health.lost(self.timer.now(), self.store.now(), why) {
            tracing::error!(provider = upstream.name, "connections to a provider keep failing; it rests for a while");
        }
    }

    /// A key is refused by the provider itself. It is switched off until a trial passes again; without another one the
    /// provider is switched off too (PAR-153). Returns whether another key is left.
    pub(crate) async fn key_failed(&self, provider: &Provider, options: &Options, key: i64, why: &str) -> bool {
        let is_usable = |k: &&ProviderKey| {
            k.state == ProviderKeyState::On && k.secret.is_some() && Some(k.id) != options.profile_key && k.id != key
        };
        let has_another = provider.keys.iter().any(|k| is_usable(&k));
        let (id, name, why) = (provider.id, provider.name.clone(), why.to_owned());
        let written = self.store.write(move |tx| mark_failed(tx, id, &name, key, &why, has_another)).await;
        if let Err(error) = written {
            tracing::error!(%error, "a failed provider key could not be noted");
        }
        has_another
    }

    /// The owner's account at the provider cannot pay or is on hold. Everybody else is sent elsewhere for a while.
    pub(crate) fn account_trouble(self: &Arc<Self>, upstream: &Upstream, why: &str) {
        let (rest, is_new) = upstream.health.account_trouble(self.timer.now(), self.store.now(), why);
        if is_new {
            tracing::error!(
                provider = upstream.name,
                why,
                seconds = rest.as_secs(),
                "the account at a provider has a problem"
            );
            let minutes = rest.as_secs().div_ceil(60);
            let reason = format!("The provider says: {why} It rests for {minutes} min and is then tried again.");
            let provider = upstream.name.clone();
            // One message an hour is enough: the pause doubles, the cause stays.
            let dedupe = format!("account:{}:{}", upstream.id.0, self.store.now().get() / 3_600_000);
            self.tell_operators(Notice::ProviderTripped { provider, reason }, dedupe);
        }
    }

    /// The provider does not know the model that our catalogue promises.
    pub(crate) fn unknown_model(self: &Arc<Self>, choice: &Choice, why: &str) {
        if choice.upstream.health.skip(choice.route, self.timer.now()) {
            let (provider, model) = (&choice.upstream.name, &choice.model);
            tracing::error!(provider, model, why, "a provider does not offer a model of the catalogue");
            let what = format!(
                "{provider} does not offer the model {model}. Its route is left out for 10 minutes. The provider says: {why}"
            );
            let dedupe = format!("route:{}:{}", choice.route, self.store.now().get() / 86_400_000);
            self.tell_operators(Notice::Oddity { what }, dedupe);
        }
    }

    /// A provider sent us to another address. No client of ours follows that.
    pub(crate) fn redirected(self: &Arc<Self>, upstream: &Upstream, status: u16) {
        let what = format!("{} answered a request with a redirect ({status}). It was not followed.", upstream.name);
        let dedupe = format!("redirect:{}:{}", upstream.id.0, self.store.now().get() / 86_400_000);
        self.tell_operators(Notice::Oddity { what }, dedupe);
    }

    /// The provider refused the content of a customer. That stands on the account, for an operator to look at.
    pub(crate) fn mark_account(self: &Arc<Self>, user: UserId) {
        let store = self.store.clone();
        self.tasks.spawn_to_the_end(async move {
            let marked = store.write(move |tx| {
                let sql = "UPDATE users SET risk_flags = json_insert(risk_flags, '$[#]', 'provider_refused')
                           WHERE id = ?1 AND NOT EXISTS
                               (SELECT 1 FROM json_each(users.risk_flags) WHERE value = 'provider_refused')";
                tx.prepare_cached(sql)?.execute([user])?;
                Ok::<_, StoreError>(())
            });
            if let Err(error) = marked.await {
                tracing::error!(%error, "an account could not be marked");
            }
        });
    }

    /// Sends a message to the operators, once for every `dedupe` text.
    pub(crate) fn tell_operators(self: &Arc<Self>, notice: Notice, dedupe: String) {
        let store = self.store.clone();
        self.tasks.spawn_to_the_end(async move {
            let told = store.write(move |tx| outbox::push(tx, outbox::To::Operators, &notice, &dedupe).map(|_| ()));
            if let Err(error) = told.await {
                tracing::error!(%error, "the operators could not be told");
            }
        });
    }

    /// Once a minute: tries keys that have failed, and the providers that were switched off because of them. What works
    /// again is switched on again.
    pub(crate) async fn try_failed(self: &Arc<Self>) -> Result<(), String> {
        let catalogue = self.store.catalogue();
        for provider in &catalogue.providers {
            let is_open = matches!(provider.state, ProviderState::On | ProviderState::Tripped);
            let failed: Vec<&ProviderKey> = provider
                .keys
                .iter()
                .filter(|key| key.state == ProviderKeyState::Failed && key.secret.is_some())
                .collect();
            if !is_open || failed.is_empty() {
                continue;
            }
            let Ok(upstream) = self.providers.get(provider) else { continue };
            for key in failed {
                if self.try_key(&upstream, key).await == Trial::Works {
                    let (id, name, key) = (provider.id, provider.name.clone(), key.id);
                    let written = self.store.write(move |tx| mark_working(tx, id, &name, key)).await;
                    written.map_err(|error| error.to_string())?;
                }
            }
        }
        Ok(())
    }
}

fn mark_failed(tx: &Tx, id: ProviderId, name: &str, key: i64, why: &str, has_another: bool) -> Result<(), StoreError> {
    let now = tx.now();
    let sql = "UPDATE provider_keys SET state = 'failed', last_error = ?2 WHERE id = ?1 AND state = 'on'";
    let is_new = tx.prepare_cached(sql)?.execute((key, why))? > 0;
    let mut reason = format!("A key was refused: {why}");
    let mut is_tripped = false;
    if !has_another {
        let sql = "UPDATE providers SET state = 'tripped', state_reason = ?2, state_at = ?3, updated_at = ?3
                   WHERE id = ?1 AND state = 'on'";
        is_tripped = tx.prepare_cached(sql)?.execute((id, why, now))? > 0;
        reason.push_str(" No other key is left, so the provider is switched off until one works again.");
    }
    if is_new || is_tripped {
        let notice = Notice::ProviderTripped { provider: name.to_owned(), reason };
        outbox::push(tx, outbox::To::Operators, &notice, &format!("key:{key}:{}", now.get() / 60_000))?;
    }
    Ok(())
}

fn mark_working(tx: &Tx, id: ProviderId, name: &str, key: i64) -> Result<(), StoreError> {
    let now = tx.now();
    let sql = "UPDATE provider_keys SET state = 'on', last_ok_at = ?2, last_error = NULL
               WHERE id = ?1 AND state = 'failed'";
    if tx.prepare_cached(sql)?.execute((key, now))? == 0 {
        return Ok(());
    }
    let since: Option<i64> = tx
        .prepare_cached("SELECT state_at FROM providers WHERE id = ?1 AND state = 'tripped'")?
        .query_row([id], |r| r.get(0))
        .or_else(|error| if error == rusqlite::Error::QueryReturnedNoRows { Ok(None) } else { Err(error) })?;
    let sql = "UPDATE providers SET state = 'on', state_reason = NULL, state_at = ?2, updated_at = ?2
               WHERE id = ?1 AND state = 'tripped'";
    if tx.prepare_cached(sql)?.execute((id, now))? > 0 {
        let minutes = (now.get() - since.unwrap_or(now.get())).max(0) / 60_000;
        let minutes = u32::try_from(minutes).unwrap_or(u32::MAX);
        let notice = Notice::ProviderBack { provider: name.to_owned(), minutes };
        outbox::push(tx, outbox::To::Operators, &notice, &format!("back:{}:{}", id.0, now.get() / 60_000))?;
    }
    Ok(())
}

/// The beginning of a provider's answer, for the operator. Never for a customer.
pub(crate) fn first_words(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(&body[..body.len().min(2_000)]).into_owned();
    let read: Option<String> = serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|json| json.pointer("/error/message").and_then(|m| m.as_str()).map(str::to_owned));
    read.unwrap_or(text).chars().filter(|c| !c.is_control()).take(300).collect()
}
