//! The customers' own profiles at a provider, so that a ban there hits one customer and not all of them (20-relay.md 5.8).
//!
//! It works only for a provider whose options name a credential for it (`profile_key`, a row of `provider_keys` that is used
//! for nothing else). The job on the active server makes one profile for every customer who has paid, and reads every fifteen
//! minutes which of them the provider has restricted or banned.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use blance_common::{Country, Ms, ProviderId, Secret, UserId, Usr};
use blance_shapes::Code;
use blance_store::catalogue::Provider;
use blance_store::names::{EndUserState, ProviderState};
use blance_store::switches::{self, NewSwitch, Target};
use blance_store::{Conn, StoreError, Tx};
use blance_vault::Domain;
use data_encoding::HEXLOWER;
use http::{HeaderMap, HeaderValue, Method, header};
use rusqlite::OptionalExtension as _;
use serde_json::{Value, json};

use crate::provider::{Options, Profiles, USER_AGENT, Upstream};
use crate::relay::Relay;
use crate::route::Choice;
use crate::trouble::first_words;
use crate::words::Deny;

/// Profiles made in one round: they are made one after the other, because making one twice cannot be undone.
const PER_ROUND: usize = 50;
const CHECK_EVERY: i64 = 15 * 60_000;
/// Pages of the list of restricted profiles that are read at most.
const MOST_PAGES: usize = 50;

/// A customer without a profile.
struct Newcomer {
    user: UserId,
    id: blance_common::Id<Usr>,
    country: Option<Country>,
    kind: Option<String>,
    since: Ms,
}

impl Relay {
    /// The profile that goes along with a request. `Err`: this provider must not be asked for this customer now.
    pub(crate) async fn profile(&self, user: UserId, choice: &Choice) -> Result<Option<String>, Deny> {
        if choice.options.profiles == Profiles::Off {
            return Ok(None);
        }
        let provider = choice.provider;
        let found: Result<Option<(String, EndUserState)>, StoreError> = self
            .store
            .read(move |c| {
                let sql = "SELECT profile, state FROM end_users WHERE user_id = ?1 AND provider_id = ?2";
                let mut statement = c.prepare_cached(sql)?;
                Ok(statement.query_row((user, provider), |r| Ok((r.get(0)?, r.get(1)?))).optional()?)
            })
            .await;
        match found.map_err(|error| Deny::internal(&error))? {
            // The switch for this customer at this provider says the same. This is the second lock on the door.
            Some((_, EndUserState::Banned)) => {
                let mut deny = Deny::plain(Code::ModelUnavailable);
                deny.error = deny.error.never_again();
                Err(deny)
            }
            Some((profile, _)) => Ok(Some(profile)),
            None if choice.options.profiles == Profiles::Required => Err(Deny::plain(Code::ModelUnavailable).after(5)),
            None => Ok(None),
        }
    }

    /// The job `end_users`.
    pub(crate) async fn keep_profiles(self: Arc<Self>, now: Ms) -> Result<(), String> {
        let catalogue = self.store.catalogue();
        let is_check_due = now.get() - self.profiles_checked.load(Ordering::Relaxed) >= CHECK_EVERY;
        for provider in catalogue.providers.iter().filter(|p| p.state == ProviderState::On) {
            let options = Options::of(provider);
            let Some(credential) = credential(provider, &options) else { continue };
            let upstream = self.providers.get(provider).map_err(|error| error.to_string())?;
            self.make_profiles(&upstream, &options, credential).await?;
            if is_check_due {
                self.read_enforcement(&upstream, credential).await?;
            }
        }
        if is_check_due {
            self.profiles_checked.store(now.get(), Ordering::Relaxed);
        }
        Ok(())
    }

    async fn ask_about_profiles(
        &self,
        upstream: &Upstream,
        credential: &Secret<String>,
        (method, path): (Method, &str),
        body: Option<Value>,
    ) -> Result<Value, String> {
        let mut head = HeaderMap::new();
        head.insert("anthropic-version", HeaderValue::from_static("2026-10-21"));
        head.insert(header::USER_AGENT, HeaderValue::from_static(USER_AGENT));
        head.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
        // This credential is a token and goes where tokens go, also at a provider that takes keys in another header.
        let mut login = HeaderValue::from_str(&format!("Bearer {}", credential.expose()))
            .map_err(|_| "the credential for profiles has characters that cannot be sent".to_owned())?;
        login.set_sensitive(true);
        head.insert(header::AUTHORIZATION, login);
        let body = body.map(|body| body.to_string().into()).unwrap_or_default();
        let said = self.ask(upstream, (method, path), head, None, body).await.map_err(|error| error.to_string())?;
        if !said.status.is_success() {
            return Err(format!("HTTP {}: {}", said.status.as_u16(), first_words(&said.body)));
        }
        serde_json::from_slice(&said.body).map_err(|_| "an answer about profiles cannot be read".to_owned())
    }

    async fn make_profiles(
        &self,
        upstream: &Upstream,
        options: &Options,
        credential: &Secret<String>,
    ) -> Result<(), String> {
        let provider = upstream.id;
        let newcomers = self.store.read(move |c| newcomers(c, provider)).await.map_err(|error| error.to_string())?;
        for newcomer in newcomers {
            let name = self.store.vault().mac(Domain::EndUser, newcomer.id.to_string().as_bytes());
            let mut details = json!({
                "reference_id": HEXLOWER.encode(&name[..16]),
                "onboarded_at": newcomer.since.rfc3339(),
                "entity_type": if newcomer.kind.as_deref() == Some("company") { "business" } else { "individual" },
            });
            if let Some(country) = newcomer.country {
                details["country"] = country.as_str().into();
            }
            let body = json!({"access_type": options.profile_access, "external_user_details": details});
            let question = (Method::POST, "/v1/user_profiles");
            let made = self.ask_about_profiles(upstream, credential, question, Some(body)).await?;
            let profile = made.get("id").and_then(Value::as_str).ok_or("a new profile has no id")?.to_owned();
            let (user, state) = (newcomer.user, state_of(&made));
            // Stored before it is used the first time: a second one for the same customer would lose what came before.
            let saved = self.store.write(move |tx| save(tx, user, provider, &profile, state)).await;
            saved.map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    /// Reads which profiles are restricted or banned, page by page. Whoever is not in the list any more is free again,
    /// except after a ban: that is lifted by an operator.
    async fn read_enforcement(&self, upstream: &Upstream, credential: &Secret<String>) -> Result<(), String> {
        let first = "/v1/user_profiles?limit=100&enforcement_status[]=restricted&enforcement_status[]=banned";
        let (mut path, mut listed) = (first.to_owned(), Vec::new());
        for _ in 0..MOST_PAGES {
            let page = self.ask_about_profiles(upstream, credential, (Method::GET, &path), None).await?;
            for profile in page.get("data").and_then(Value::as_array).into_iter().flatten() {
                if let Some(id) = profile.get("id").and_then(Value::as_str) {
                    listed.push((id.to_owned(), state_of(profile)));
                }
            }
            let Some(next) = page.get("next_page").and_then(Value::as_str) else { break };
            let next: String = url::form_urlencoded::byte_serialize(next.as_bytes()).collect();
            path = format!("{first}&page={next}");
        }
        let provider = upstream.id;
        let written = self.store.write(move |tx| take_over(tx, provider, &listed)).await;
        written.map_err(|error| error.to_string())
    }
}

/// The credential that may make profiles.
fn credential<'p>(provider: &'p Provider, options: &Options) -> Option<&'p Secret<String>> {
    let row = options.profile_key?;
    provider.keys.iter().find(|key| key.id == row)?.secret.as_ref()
}

fn state_of(profile: &Value) -> EndUserState {
    match profile.get("enforcement_status").and_then(Value::as_str) {
        Some("banned") => EndUserState::Banned,
        Some("restricted" | "pending") => EndUserState::Restricted,
        _ => EndUserState::Ok,
    }
}

/// Customers who have paid and have no profile yet, the oldest first.
fn newcomers(c: &Conn, provider: ProviderId) -> Result<Vec<Newcomer>, StoreError> {
    let sql = "SELECT u.id, u.public_id, u.country, u.account_kind, u.created_at
               FROM users u JOIN wallets w ON w.user_id = u.id
               WHERE w.paid = 1 AND u.state = 'active'
                 AND NOT EXISTS (SELECT 1 FROM end_users e WHERE e.user_id = u.id AND e.provider_id = ?1)
               ORDER BY u.id LIMIT ?2";
    let mut statement = c.prepare_cached(sql)?;
    let rows = statement.query_map((provider, i64::try_from(PER_ROUND).unwrap_or(1)), |r| {
        Ok(Newcomer { user: r.get(0)?, id: r.get(1)?, country: r.get(2)?, kind: r.get(3)?, since: r.get(4)? })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn save(tx: &Tx, user: UserId, provider: ProviderId, profile: &str, state: EndUserState) -> Result<(), StoreError> {
    let sql = "INSERT INTO end_users (user_id, provider_id, profile, state, checked_at) VALUES (?1, ?2, ?3, ?4, ?5)
               ON CONFLICT (user_id, provider_id) DO NOTHING";
    tx.prepare_cached(sql)?.execute((user, provider, profile, state, tx.now()))?;
    Ok(())
}

fn take_over(tx: &Tx, provider: ProviderId, listed: &[(String, EndUserState)]) -> Result<(), StoreError> {
    let sql = "UPDATE end_users SET state = 'ok', checked_at = ?2 WHERE provider_id = ?1 AND state = 'restricted'";
    tx.prepare_cached(sql)?.execute((provider, tx.now()))?;
    for (profile, state) in listed {
        let sql = "UPDATE end_users SET state = ?3, checked_at = ?4
                   WHERE provider_id = ?1 AND profile = ?2 AND state <> 'banned'
                   RETURNING (SELECT public_id FROM users WHERE id = user_id)";
        let changed: Option<blance_common::Id<Usr>> =
            tx.prepare_cached(sql)?.query_row((provider, profile, state, tx.now()), |r| r.get(0)).optional()?;
        if let Some(customer) = changed.filter(|_| *state == EndUserState::Banned) {
            let switch = NewSwitch {
                target: Target::CustomerProvider(customer, provider),
                reason: "The provider has banned the profile of this customer.".to_owned(),
                public_text: None,
                stop_running: true,
                until: None,
            };
            switches::set(tx, &switch, "system")?;
        }
    }
    Ok(())
}
