//! `/api/v1`: what a program may know about the account. Its table also holds the keys and the live stream.

use axum::extract::Path;
use axum::http::{Method, Uri};
use blance_accounts::Customer;
use blance_accounts::programs::Holder;
use blance_common::{Id, Key, Req};
use blance_shapes::{DeviceRef, Me, Page, Scope};
use blance_store::{Conn, Store, StoreError, facts};
use blance_views::{Cursor, GroupBy, Period, RequestFilter, StateFilter};
use rusqlite::OptionalExtension as _;

use crate::answer::{Answer, Refusal, json};
use crate::door::{CHANGE, Caller, LISTEN, LOOK, MAKE, SUMS};
use crate::limits::Limit;
use crate::read::Fields;
use crate::table::{Need, Route};
use crate::{keys, live};

/// Every address of `/api/v1`.
pub fn routes() -> Vec<Route> {
    const READ: Need = Need::Token(Scope::AccountRead);
    const KEYS: Need = Need::Token(Scope::KeysRead);
    const WRITE: Need = Need::Token(Scope::KeysWrite);
    const ONE_KEY: &str = "/api/v1/keys/{id}";
    const fn at(limit: Limit) -> Option<Limit> {
        Some(limit)
    }
    vec![
        Route::new(Method::GET, "/api/v1/me", READ, at(LOOK), me),
        Route::new(Method::GET, "/api/v1/balance", READ, at(LOOK), balance),
        Route::new(Method::GET, "/api/v1/models", READ, at(LOOK), models),
        Route::new(Method::GET, "/api/v1/requests/{id}", READ, at(LOOK), receipt),
        Route::new(Method::GET, "/api/v1/requests", READ, at(SUMS), requests),
        Route::new(Method::GET, "/api/v1/usage", READ, at(SUMS), usage),
        Route::new(Method::GET, "/api/v1/floor", READ, at(SUMS), floor),
        Route::new(Method::GET, "/api/v1/live", READ, at(LISTEN), live::listen),
        Route::new(Method::GET, "/api/v1/keys", KEYS, at(LOOK), keys::list),
        Route::new(Method::GET, ONE_KEY, KEYS, at(LOOK), keys::one),
        Route::new(Method::POST, "/api/v1/keys", WRITE, at(MAKE), keys::create),
        Route::new(Method::PATCH, ONE_KEY, WRITE, at(CHANGE), keys::change),
        Route::new(Method::DELETE, ONE_KEY, WRITE, at(CHANGE), keys::delete),
    ]
}

/// Reads an id of an address. A text that is none names nothing.
pub(crate) fn id<K: blance_common::Prefix>(text: &str) -> Result<Id<K>, Refusal> {
    text.parse().map_err(|_| Refusal::no_such_thing())
}

async fn me(caller: Caller) -> Answer {
    let grant = caller.grant.clone();
    let me = caller.api.store.read(move |c| {
        let who = &grant.customer;
        let account = blance_views::account(c, who)?;
        let device = match &grant.holder {
            Holder::Device { row, id, name } => {
                Some(DeviceRef { id: *id, name: name.clone(), key_id: key_of_device(c, *row)? })
            }
            Holder::Token { .. } => None,
        };
        Ok::<_, StoreError>(Me {
            id: who.id,
            username: account.username,
            display_name: account.display_name,
            email: account.email,
            time_zone: account.time_zone,
            language: account.language.to_owned(),
            country: account.country,
            scopes: grant.scopes.clone(),
            device,
        })
    });
    json(&me.await?)
}

/// The key a device spends with. `None`: the customer has deleted it.
fn key_of_device(c: &Conn, device: i64) -> Result<Option<Id<Key>>, StoreError> {
    let sql = "SELECT public_id FROM api_keys WHERE device_id = ?1 AND kind = 'device' AND state <> 'deleted'";
    Ok(c.prepare_cached(sql)?.query_row([device], |r| r.get(0)).optional()?)
}

async fn balance(caller: Caller) -> Answer {
    balance_of(&caller.api.store, &caller.grant.customer).await
}

pub(crate) async fn balance_of(store: &Store, who: &Customer) -> Answer {
    let user = who.user;
    json(&store.read(move |c| facts::balance(c, user)).await?)
}

async fn models(caller: Caller) -> Answer {
    let (who, visitor) = (caller.grant.customer.clone(), caller.network.country);
    json(&Page::whole(caller.api.store.read(move |c| blance_views::models(c, &who, visitor)).await?))
}

async fn floor(caller: Caller, address: Uri) -> Answer {
    let fields = Fields::of_query(address.query(), &["key"])?;
    let key = fields.get("key").map(id::<Key>).transpose()?;
    floor_of(&caller.api.store, &caller.grant.customer, key).await
}

pub(crate) async fn floor_of(store: &Store, who: &Customer, key: Option<Id<Key>>) -> Answer {
    let who = who.clone();
    let floor = store.read(move |c| match key {
        Some(key) => blance_views::key_floor(c, &who, key),
        None => blance_views::floor(c, &who),
    });
    json(&floor.await?)
}

async fn usage(caller: Caller, address: Uri) -> Answer {
    usage_of(&caller.api.store, &caller.grant.customer, address.query()).await
}

/// `?from=2026-12-16&to=2026-12-23&group_by=model`: days of the account's zone, the day `to` is not included. Nothing at
/// all means the last seven days, and `from` alone goes up to today.
pub(crate) async fn usage_of(store: &Store, who: &Customer, query: Option<&str>) -> Answer {
    let fields = Fields::of_query(query, &["from", "to", "group_by"])?;
    let by = match fields.get("group_by") {
        Some(text) => {
            GroupBy::parse(text).ok_or_else(|| Refusal::field("group_by", "group_by is day, model or key."))?
        }
        None => GroupBy::default(),
    };
    let (from, to) = (fields.get("from"), fields.get("to"));
    let period = Period::read(&who.zone, None, None, from, to).ok_or_else(|| wrong_days(who, from, to))?;
    let who = who.clone();
    json(&store.read(move |c| blance_views::usage(c, &who, period, by, None, None)).await?)
}

/// Which of the two days makes no sense.
fn wrong_days(who: &Customer, from: Option<&str>, to: Option<&str>) -> Refusal {
    for (name, text) in [("from", from), ("to", to)] {
        if text.is_some_and(|text| blance_views::day(&who.zone, text).is_none()) {
            return Refusal::field(name, format!("{name} is a day such as 2026-12-23."));
        }
    }
    match from {
        None => Refusal::field("from", "Send from together with to."),
        Some(_) => Refusal::field("to", "to has to be later than from. The day in to is not included."),
    }
}

/// `?limit=20&cursor=…&failed=1`: everything there is, newest first.
async fn requests(caller: Caller, address: Uri) -> Answer {
    let fields = Fields::of_query(address.query(), &["limit", "cursor", "failed"])?;
    let limit = fields.number("limit", 1..=200, 50)?;
    let after = match fields.get("cursor") {
        Some(text) => {
            let cursor = Cursor::parse(text);
            Some(cursor.ok_or_else(|| Refusal::field("cursor", "Send next_cursor of the answer before as it is."))?)
        }
        None => None,
    };
    let state = match fields.get("failed") {
        None | Some("0") => None,
        Some("1") => Some(StateFilter::Failed),
        Some(_) => return Err(Refusal::field("failed", "failed is 1 or 0.")),
    };
    let who = caller.grant.customer.clone();
    let part = caller.api.store.read(move |c| {
        let filter = RequestFilter { period: Period::All, state, ..RequestFilter::default() };
        blance_views::request_rows(c, &who, &filter, after.as_ref(), limit as usize)
    });
    let part = part.await?;
    json(&Page { data: part.rows, next_cursor: part.next.map(|next| next.to_string()) })
}

async fn receipt(caller: Caller, Path(request): Path<String>) -> Answer {
    let (request, who) = (id::<Req>(&request)?, caller.grant.customer.clone());
    json(&caller.api.store.read(move |c| blance_views::receipt(c, &who, request)).await?)
}
