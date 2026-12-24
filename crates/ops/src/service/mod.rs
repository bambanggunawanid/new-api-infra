//! `/service`: providers, models and prices, stops, settings, health (PAR-144 to PAR-164).

pub(crate) mod health;
mod model_edit;
mod models;
mod offers;
mod options;
mod price;
mod price_form;
mod provider_edit;
mod provider_keys;
mod providers;
mod routes;
mod settings;
pub(crate) mod stops;
mod switches;

use std::ops::Deref;
use std::sync::Arc;

use axum::Router;
use axum::response::Redirect;
use axum::routing::{get, post};
use blance_common::ProviderId;
use blance_store::catalogue::{Catalogue, Countries, Model, Provider};
use blance_store::names::{ModelState, ProviderState};
use blance_views::ops::{self, Obstacle, Silence};
use serde_json::{Value, json};

use crate::desk::Desk;
use crate::fault::Fault;
use crate::{Ops, words};

pub(crate) fn routes() -> Router<Arc<Ops>> {
    Router::new()
        .route("/service", get(async || Redirect::to("/service/providers")))
        .route("/service/providers", get(providers::list))
        .route("/service/providers/new", get(provider_edit::new).post(provider_edit::new))
        .route("/service/providers/{id}", get(providers::one))
        .route("/service/providers/{id}/edit", get(provider_edit::edit).post(provider_edit::edit))
        .route("/service/providers/{id}/move", get(provider_edit::address).post(provider_edit::address))
        .route("/service/providers/{id}/approval", get(provider_edit::approval).post(provider_edit::approval))
        .route("/service/providers/{id}/on", get(provider_edit::on).post(provider_edit::on))
        .route("/service/providers/{id}/off", get(provider_edit::off).post(provider_edit::off))
        .route("/service/providers/{id}/delete", get(provider_edit::delete).post(provider_edit::delete))
        .route("/service/providers/{id}/test", post(offers::test))
        .route("/service/providers/{id}/balance", post(offers::balance))
        .route("/service/providers/{id}/offers", get(offers::offers).post(offers::offers))
        .route("/service/providers/{id}/keys/new", get(provider_keys::add).post(provider_keys::add))
        .route("/service/providers/{id}/keys/{key}/{change}", get(provider_keys::change).post(provider_keys::change))
        .route("/service/models", get(models::list))
        .route("/service/models/new", get(model_edit::new).post(model_edit::new))
        .route("/service/models/{slug}", get(models::one))
        .route("/service/models/{slug}/edit", get(model_edit::edit).post(model_edit::edit))
        .route("/service/models/{slug}/state", get(model_edit::state).post(model_edit::state))
        .route("/service/models/{slug}/price", get(price::set).post(price::set))
        .route("/service/models/{slug}/prices/{id}/withdraw", get(price::withdraw).post(price::withdraw))
        .route("/service/models/{slug}/routes/new", get(routes::add).post(routes::add))
        .route("/service/models/{slug}/routes/{route}", get(routes::edit).post(routes::edit))
        .route("/service/models/{slug}/routes/{route}/remove", get(routes::remove).post(routes::remove))
        .route("/service/switches", get(switches::page))
        .route("/service/switches/new", get(switches::set).post(switches::set))
        .route("/service/switches/lift", get(switches::lift).post(switches::lift))
        .route("/service/settings", get(settings::page))
        .route("/service/settings/test-mail", post(settings::test_mail))
        .route("/service/settings/{key}", get(settings::change).post(settings::change))
        .route("/service/health", get(health::page))
        .route("/service/health/confirm-copy", get(health::confirm_copy).post(health::confirm_copy))
}

fn tabs() -> Value {
    json!([
        {"id": "providers", "href": "/service/providers", "name": "Providers"},
        {"id": "models", "href": "/service/models", "name": "Models and prices"},
        {"id": "switches", "href": "/service/switches", "name": "Stops"},
        {"id": "settings", "href": "/service/settings", "name": "Settings"},
        {"id": "health", "href": "/service/health", "name": "Health"},
    ])
}

/// One thing of the catalogue, together with the catalogue it was read from. A provider holds its keys, so it is never copied.
struct Of<T> {
    catalogue: Arc<Catalogue>,
    at: usize,
    list: fn(&Catalogue) -> &[T],
}

impl<T> Deref for Of<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &(self.list)(&self.catalogue)[self.at]
    }
}

fn of<T>(desk: &Desk, list: fn(&Catalogue) -> &[T], is_it: impl Fn(&T) -> bool) -> Result<Of<T>, Fault> {
    let catalogue = desk.ops.store().catalogue();
    let at = list(&catalogue).iter().position(is_it).ok_or(Fault::NotFound)?;
    Ok(Of { catalogue, at, list })
}

/// The provider that an address names by its number. A deleted one has no page.
fn provider(desk: &Desk, id: &str) -> Result<Of<Provider>, Fault> {
    let id = ProviderId(id.parse().map_err(|_| Fault::NotFound)?);
    of(desk, |c| c.providers.as_slice(), |p| p.id == id && p.state != ProviderState::Deleted)
}

fn model(desk: &Desk, slug: &str) -> Result<Of<Model>, Fault> {
    of(desk, |c| c.models.as_slice(), |m| m.slug == slug)
}

/// The state that a model had before this member of staff switched it off. Only they, an owner aside, may give it back.
async fn own_stop(desk: &Desk, m: &Model) -> Result<Option<String>, Fault> {
    if desk.is_owner() || m.state != ModelState::Off {
        return Ok(None);
    }
    let slug = m.slug.clone();
    desk.ask(move |c, op| ops::own_stop(c, op, "model.switched", ("model", &slug))).await
}

/// Whether this operator may switch a provider on: owners always, staff when it was they who switched it off.
async fn may_start(desk: &Desk, p: &Provider) -> Result<bool, Fault> {
    if desk.is_owner() {
        return Ok(true);
    }
    let id = p.id.0.to_string();
    let was = desk.ask(move |c, op| ops::own_stop(c, op, "provider.off", ("provider", &id))).await?;
    Ok(p.state == ProviderState::Off && was.as_deref() == Some("on"))
}

fn href_provider(id: ProviderId) -> String {
    format!("/service/providers/{}", id.0)
}

pub(crate) fn href_model(slug: &str) -> String {
    format!("/service/models/{}", crate::fields::piece(slug))
}

/// Why nobody can use a model that is on sale, as a state for lists.
fn silent_word(why: &Silence) -> words::State {
    match why {
        Silence::Stopped | Silence::Provider { why: Obstacle::Stopped, .. } => ("stopped", "Stopped by us", "is-stop"),
        _ => ("stopped", "Nobody answers", "is-stop"),
    }
}

/// `signup.open` as the page of the settings calls it.
pub(crate) fn setting_name(key: &str) -> String {
    settings::label(key).unwrap_or(key).to_owned()
}

/// Which countries a provider serves, in a few words.
fn countries(countries: &Countries) -> String {
    match countries {
        Countries::Everywhere => "every country, it has no rule".to_owned(),
        Countries::Only(list) if list.is_empty() => "nobody, no country is on the list".to_owned(),
        Countries::Only(list) => blance_money::text::plural(list.len() as u64, "country", "countries"),
    }
}
