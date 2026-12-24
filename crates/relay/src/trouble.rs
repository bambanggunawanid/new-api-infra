//! When a provider refuses us: keys that stopped working, trouble with the owner's account, models it does not know. One
//! customer must never be able to take a provider or a model away from everybody, so a refusal is only believed when it
//! is certain: when its code says so, or after the key itself was tried and the provider's own list was read
//! (35-security.md 1).

use std::sync::Arc;

use blance_common::{ProviderId, UserId};
use blance_shapes::Notice;
use blance_store::catalogue::{Provider, ProviderKey};
use blance_store::names::{ProviderKeyState, ProviderState};
use blance_store::{StoreError, Tx, outbox};
use blance_wire::error::{AccountSign, Judged, judge, repeats};
use http::HeaderMap;
use percent_encoding::percent_decode_str;

use crate::ask::{Said, Trial};
use crate::provider::{Options, Upstream};
use crate::relay::Relay;
use crate::route::Choice;

const DAY: i64 = 86_400_000;

/// Everything of a request that a customer has written and a provider can repeat.
pub(crate) struct Sent<'a> {
    pub headers: &'a HeaderMap,
    /// What stood behind the path, when it was passed on.
    pub query: Option<&'a str>,
    pub body: &'a [u8],
}

impl Sent<'_> {
    fn has(&self, words: &str) -> bool {
        let query = self.query.map(|query| percent_decode_str(&query.replace('+', " ")).collect::<Vec<u8>>());
        repeats(self.body, words)
            || self.headers.values().any(|value| repeats(value.as_bytes(), words))
            || query.is_some_and(|query| repeats(&query, words))
    }
}

impl Relay {
    /// What a refusal is about. Some makers sound as if they did not have the model when they refuse what one customer has
    /// sent. Nobody else may lose it for that, so where it is not certain, the provider's list of models decides.
    pub(crate) async fn judged(self: &Arc<Self>, said: &Said, choice: &Choice, id: &str) -> Judged {
        match judge(&said.answer(&choice.model), id) {
            Judged::Catalogue { otherwise: Some(otherwise), .. } if self.is_listed(choice).await => {
                let (provider, model) = (&choice.upstream.name, &choice.model);
                let what = format!(
                    "{provider} refused a request to {model} as if it did not have the model, which it still lists. All \
                     other requests go on. It says: {}",
                    said.first_words()
                );
                self.tell_operators(Notice::Oddity { what }, format!("named:{}:{}", choice.route, self.today()));
                *otherwise
            }
            judged => judged,
        }
    }

    /// Tries a key that was refused, and switches it off if it is dead.
    pub(crate) async fn try_refused_key(&self, choice: &Choice, key: i64) -> Trial {
        let catalogue = self.store.catalogue();
        let unclear = || Trial::Unclear("the provider is gone".to_owned());
        let Some(provider) = catalogue.provider(choice.provider) else { return unclear() };
        let Some(key) = provider.keys.iter().find(|one| one.id == key) else { return unclear() };
        let trial = self.try_key(&choice.upstream, key).await;
        if let Trial::Refused(why) = &trial {
            self.key_failed(provider, &choice.options, key.id, why).await;
        }
        trial
    }

    /// A key is refused by the provider itself. It is switched off until a trial passes again; without another one the
    /// provider is switched off too (PAR-153).
    async fn key_failed(&self, provider: &Provider, options: &Options, key: i64, why: &str) {
        let is_usable = |k: &&ProviderKey| {
            k.state == ProviderKeyState::On && k.secret.is_some() && Some(k.id) != options.profile_key && k.id != key
        };
        let has_another = provider.keys.iter().any(|k| is_usable(&k));
        let (id, name, why) = (provider.id, provider.name.clone(), why.to_owned());
        let written = self.store.write(move |tx| mark_failed(tx, id, &name, key, &why, has_another)).await;
        if let Err(error) = written {
            tracing::error!(%error, "a failed provider key could not be noted");
        }
    }

    /// The provider refuses a request with an error about the owner's account. When only its words say so and the request
    /// has the same ones, the provider may just repeat them: then nobody else has to suffer for it.
    pub(crate) fn account_refused(
        self: &Arc<Self>,
        upstream: &Upstream,
        sign: AccountSign,
        says: &str,
        sent: &Sent<'_>,
    ) {
        match sign {
            AccountSign::Words(words) if sent.has(words) => {
                tracing::warn!(provider = upstream.name, "an error repeats words of the request about our account");
                let what = format!(
                    "{} refused a request with a sentence about our account there. The request has the same words, so the \
                     provider may only repeat them. All other requests go on.",
                    upstream.name
                );
                self.tell_operators(Notice::Oddity { what }, format!("repeated:{}:{}", upstream.id.0, self.today()));
            }
            _ => self.account_trouble(upstream, says),
        }
    }

    /// The owner's account at the provider cannot pay or is on hold. Everybody else is sent elsewhere for a while.
    pub(crate) fn account_trouble(self: &Arc<Self>, upstream: &Upstream, why: &str) {
        let (rest, is_new) = upstream.health.account_trouble(why);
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

    /// The provider wants to be paid before it serves a request, although the key works. Nobody but the owner pays there, so
    /// no customer is to blame. An account that is nearly empty may still serve smaller requests, so it is not paused.
    pub(crate) fn not_paid(self: &Arc<Self>, upstream: &Upstream, why: &str) {
        let what = format!(
            "{} refused a request with 402, payment required, although its key works. Look at the balance there. The \
             provider says: {why}",
            upstream.name
        );
        let dedupe = format!("unpaid:{}:{}", upstream.id.0, self.store.now().get() / 3_600_000);
        self.tell_operators(Notice::Oddity { what }, dedupe);
    }

    /// The provider does not know the model that our catalogue promises.
    pub(crate) fn unknown_model(self: &Arc<Self>, choice: &Choice, why: &str) {
        if choice.upstream.health.skip(choice.route) {
            let (provider, model) = (&choice.upstream.name, &choice.model);
            tracing::error!(provider, model, why, "a provider does not offer a model of the catalogue");
            let what = format!(
                "{provider} does not offer the model {model}. Its route is left out for 10 minutes. The provider says: {why}"
            );
            self.tell_operators(Notice::Oddity { what }, format!("route:{}:{}", choice.route, self.today()));
        }
    }

    /// A provider sent us to another address. No client of ours follows that.
    pub(crate) fn redirected(self: &Arc<Self>, upstream: &Upstream, status: u16) {
        let what = format!("{} answered a request with a redirect ({status}). It was not followed.", upstream.name);
        self.tell_operators(Notice::Oddity { what }, format!("redirect:{}:{}", upstream.id.0, self.today()));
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

    /// The number of the day, for messages that are sent once a day.
    pub(crate) fn today(&self) -> i64 {
        self.store.now().get() / DAY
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
