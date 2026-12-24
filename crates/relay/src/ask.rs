//! Small questions of our own to a provider, with the whole answer read: whether a key works, which models it lists, how
//! many tokens a text has. What a refusal means is decided in [`trouble`](crate::trouble).

use std::sync::{Arc, PoisonError};
use std::time::Duration;

use blance_common::Secret;
use blance_store::catalogue::ProviderKey;
use blance_store::names::ProviderKeyState;
use blance_wire::error::Answer;
use bytes::Bytes;
use http::{HeaderMap, Method, Request, StatusCode};
use tokio::time::Instant;

use crate::headers;
use crate::provider::{Pieces, SendError, Upstream};
use crate::relay::Relay;
use crate::route::Choice;

/// One key is tried at most this often.
const TRY_AGAIN: Duration = Duration::from_secs(10);
/// A provider's list of models is believed for this long.
const LIST_COUNTS: Duration = Duration::from_secs(60);
/// An answer to one of our own small questions has this long.
const PATIENCE: Duration = Duration::from_secs(20);
/// And is never larger than this: lists of models can be long.
const LARGEST: usize = 8 << 20;

/// What a provider has answered.
#[derive(Debug)]
pub(crate) struct Said {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl Said {
    /// For the judge of refusals. `model` is what the provider calls it.
    pub fn answer<'a>(&'a self, model: &'a str) -> Answer<'a> {
        Answer {
            status: self.status.as_u16(),
            body: &self.body,
            retry_after: headers::number(&self.headers, "retry-after"),
            should_retry: headers::should_retry(&self.headers),
            model,
        }
    }

    /// The beginning of its text, for the operator. Never for a customer.
    pub fn first_words(&self) -> String {
        let text = String::from_utf8_lossy(&self.body[..self.body.len().min(2_000)]).into_owned();
        let read: Option<String> = serde_json::from_slice::<serde_json::Value>(&self.body)
            .ok()
            .and_then(|json| json.pointer("/error/message").and_then(|m| m.as_str()).map(str::to_owned));
        read.unwrap_or(text).chars().filter(|c| !c.is_control()).take(300).collect()
    }
}

/// What came of trying a key.
#[derive(Clone, Debug)]
pub(crate) struct Tried {
    at: Instant,
    result: Trial,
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

/// The names of the models that a provider lists. Empty when it did not say.
#[derive(Debug)]
pub(crate) struct Listed {
    at: Instant,
    names: Vec<String>,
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
        if let Some(key) = key {
            headers::login(&mut head, upstream.wire(), key);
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
        self.timer.within(PATIENCE, work).await.unwrap_or_else(|| {
            let error = SendError::TooSlow(PATIENCE);
            upstream.health.note(&error);
            Err(error)
        })
    }

    /// A key of this provider that works, as far as is known. Without those that have failed for this request.
    pub(crate) fn usable_key(&self, choice: &Choice, failed: &[i64]) -> Option<(i64, Secret<String>)> {
        // From the newest snapshot: a key may have been added or switched off a second ago.
        let catalogue = self.store.catalogue();
        let mut keys = catalogue.provider(choice.provider)?.keys.iter().filter(|key| {
            key.state == ProviderKeyState::On && !failed.contains(&key.id) && Some(key.id) != choice.options.profile_key
        });
        keys.find_map(|key| Some((key.id, key.secret.clone()?)))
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
        let (question, head) = ((Method::GET, "/v1/models"), headers::own(upstream.wire()));
        match self.ask(upstream, question, head, Some(secret.expose()), Pieces::default()).await {
            Ok(said) if said.status.is_success() => Trial::Works,
            Ok(said) if matches!(said.status.as_u16(), 401..=403) => {
                Trial::Refused(format!("HTTP {}: {}", said.status.as_u16(), said.first_words()))
            }
            Ok(said) => Trial::Unclear(format!("HTTP {}", said.status.as_u16())),
            Err(error) => Trial::Unclear(error.to_string()),
        }
    }

    /// Whether the provider lists the model of this route. Requests that ask at the same time share one answer.
    pub(crate) async fn is_listed(&self, choice: &Choice) -> bool {
        let mut last = choice.upstream.listed.lock().await;
        let is_old = |list: &Listed| self.timer.now().saturating_duration_since(list.at) >= LIST_COUNTS;
        if last.as_ref().is_none_or(is_old) {
            let models = self.remote_models(choice.provider).await.unwrap_or_else(|error| {
                tracing::warn!(provider = choice.upstream.name, %error, "a provider did not list its models");
                Vec::new()
            });
            let names = models.into_iter().map(|model| model.id).collect();
            *last = Some(Listed { at: self.timer.now(), names });
        }
        // Some makers put the kind in front: `models/gemini-…`.
        let is_this =
            |name: &String| name.strip_suffix(&choice.model).is_some_and(|w| w.is_empty() || w.ends_with('/'));
        last.as_ref().is_some_and(|list| list.names.iter().any(is_this))
    }
}
