//! `/api/v1/keys`. What a token may do with which key is decided by the accounts, inside the transaction that does it.

use axum::extract::{Path, Request};
use axum::http::{HeaderName, StatusCode};
use axum::response::IntoResponse as _;
use blance_accounts::{Customer, KeyError};
use blance_common::{Id, Key};
use blance_shapes::{ApiError, Code, KeyChange, KeyCreated, KeySwitch, NewKey, Page};
use blance_store::{Store, StoreError, facts};
use rusqlite::OptionalExtension as _;
use serde_json::json;

use crate::Api;
use crate::account::id;
use crate::answer::{Answer, Refusal, json, nothing};
use crate::door::Caller;
use crate::read::{self, Field};

const ONCE: HeaderName = HeaderName::from_static("idempotency-key");

const fn field(name: &'static str, null: bool, says: &'static str) -> Field {
    Field { name, null, says }
}

const CAP: &str = "Send the cap as a whole number of micro-rupiah, for example 50000000000 for Rp 50.000.";
const PERIOD: &str = "cap_period is total, day, week or month.";
const MODELS: &str = "models is a list of model ids, or null for every model.";
const ADDRESSES: &str = "addresses is a list of addresses and ranges, or null for every address.";
const EXPIRES: &str = "expires_at is a time such as 2026-12-31T17:00:00Z, or null for no end.";

const NEW: &[Field] = &[
    field("name", false, "Send the name as text."),
    // Without a cap there is a code of its own.
    field("cap_idr_micro", true, CAP),
    field("cap_period", false, PERIOD),
    field("models", true, MODELS),
    field("addresses", true, ADDRESSES),
    field("expires_at", true, EXPIRES),
];

const CHANGES: &[Field] = &[
    field("version", false, "version is the number that you read last."),
    field("name", false, "Send the name as text."),
    field("cap_idr_micro", false, CAP),
    field("cap_period", false, PERIOD),
    field("switch", false, "switch is paused or working."),
    field("models", true, MODELS),
    field("addresses", true, ADDRESSES),
    field("expires_at", true, EXPIRES),
    field("stop_running", false, "stop_running is true or false."),
];

pub(crate) async fn list(caller: Caller) -> Answer {
    list_of(&caller.api.store, &caller.grant.customer).await
}

/// All of them at once: an account has at most as many as the setting `keys.max` says.
pub(crate) async fn list_of(store: &Store, who: &Customer) -> Answer {
    let user = who.user;
    json(&Page::whole(store.read(move |c| facts::keys(c, user)).await?))
}

pub(crate) async fn one(caller: Caller, Path(key): Path<String>) -> Answer {
    let (key, user) = (id::<Key>(&key)?, caller.grant.customer.user);
    let key = caller.api.store.read(move |c| {
        let sql = "SELECT id FROM api_keys WHERE public_id = ?1 AND user_id = ?2 AND state <> 'deleted'";
        let row = c.prepare_cached(sql)?.query_row((key, user), |r| r.get(0)).optional()?;
        facts::key(c, row.ok_or(StoreError::NotFound("the key"))?)
    });
    json(&key.await?)
}

/// 201 with the secret, also when the same `Idempotency-Key` has made the key before.
pub(crate) async fn create(caller: Caller, request: Request) -> Answer {
    let once = match request.headers().get(ONCE) {
        Some(once) => {
            let once = once.to_str().map_err(|_| Refusal::field("Idempotency-Key", "Use plain letters and digits."))?;
            Some(once.to_owned())
        }
        None => None,
    };
    let body = read::body(request, read::JSON).await?;
    // Without a name the accounts have a better sentence than "a field is missing".
    let new: NewKey = read::object(&body, NEW, &[("name", json!(""))])?;
    let api = &caller.api;
    let made = api.accounts.create_key(&*caller.grant, new, once).await.map_err(|error| match error {
        KeyError::ConfirmInBrowser(_) => {
            let says = "This is more than the token may let be spent. Create the key on the website.";
            Refusal::from(ApiError::with(Code::ConfirmInBrowser, says)).page(api.config.site.at("/app/keys/new"))
        }
        KeyError::AlreadyCreated(Some(key)) => {
            let says = "This key was already created. Its secret is shown here only for 10 minutes. Open the key on the website.";
            Refusal::with(Code::AlreadyCreated, says).page(api.page_of(key))
        }
        error => error.into(),
    })?;
    let mut answer = json(&KeyCreated { key: made.key, secret: made.secret.expose().clone() })?;
    *answer.status_mut() = StatusCode::CREATED;
    Ok(answer.into_response())
}

pub(crate) async fn change(caller: Caller, Path(key): Path<String>, request: Request) -> Answer {
    let key = id::<Key>(&key)?;
    let body = read::body(request, read::JSON).await?;
    // −1 is no version of any key, so a missing one is noticed.
    let change: KeyChange = read::object(&body, CHANGES, &[("version", json!(-1))])?;
    let pause = KeyChange {
        version: change.version,
        switch: Some(KeySwitch::Paused),
        stop_running: change.stop_running,
        ..KeyChange::default()
    };
    // Stopping a key must never fail because of a version.
    if change.version == -1 && change != pause {
        return Err(Refusal::field("version", "Send the version that you read last."));
    }
    let done = caller.api.accounts.update_key(&*caller.grant, key, change.clone()).await;
    json(&done.map_err(|error| match error {
        KeyError::ConfirmInBrowser(_) => caller.api.only_on_the_website(key, &change),
        error => error.into(),
    })?)
}

pub(crate) async fn delete(caller: Caller, Path(key): Path<String>) -> Answer {
    caller.api.accounts.delete_key(&*caller.grant, id::<Key>(&key)?).await?;
    nothing()
}

impl Api {
    pub(crate) fn page_of(&self, key: Id<Key>) -> String {
        self.config.site.at(&format!("/app/keys/{key}"))
    }

    /// Names what this token may not do with this key. A change that wants several things names the first.
    fn only_on_the_website(&self, key: Id<Key>, change: &KeyChange) -> Refusal {
        let (name, says) = if change.cap_idr_micro.is_some() || change.cap_period.is_some() {
            let name = if change.cap_idr_micro.is_some() { "cap_idr_micro" } else { "cap_period" };
            (name, "This token may not raise the cap of this key so far. Raise it on the website.")
        } else if change.switch == Some(KeySwitch::Working) {
            ("switch", "This token may not resume this key. Resume it on the website.")
        } else {
            let name = match (&change.models, &change.addresses) {
                (Some(_), _) => "models",
                (_, Some(_)) => "addresses",
                _ => "expires_at",
            };
            (name, "This token may not remove a limit of this key. Remove it on the website.")
        };
        Refusal::from(ApiError::with(Code::ConfirmInBrowser, says).at(name)).page(self.page_of(key))
    }
}
