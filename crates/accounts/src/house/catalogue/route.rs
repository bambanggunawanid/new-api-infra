use blance_common::{ModelId, ProviderId};
use blance_money::Price;
use blance_store::names::ModelState;
use blance_store::{Conn, StoreError, Tx};
use rusqlite::OptionalExtension as _;
use serde_json::json;

use super::model::Row as Model;
use super::price::{check_cost, cost_json};
use super::provider::Row as Provider;
use crate::Accounts;
use crate::house::operators::{By, Told};
use crate::house::{Field, OpsError};

/// Which provider serves a model, and under which name there (PAR-146).
#[derive(Clone, Debug, PartialEq)]
pub struct NewRoute {
    pub model: ModelId,
    pub provider: ProviderId,
    pub rules: RouteChange,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RouteChange {
    /// What the model is called there. Empty: the same as here.
    pub upstream_model: String,
    /// The lowest number is asked first.
    pub priority: i64,
    /// Among routes of the same priority: this share of the customers.
    pub weight: u32,
    pub enabled: bool,
    /// Replaces the cost of the price when this provider charges something else.
    pub cost: Option<Price>,
}

impl Default for RouteChange {
    fn default() -> Self {
        Self { upstream_model: String::new(), priority: 1, weight: 1, enabled: true, cost: None }
    }
}

impl RouteChange {
    fn check(&self, slug: &str) -> Result<String, OpsError> {
        let mut wrong = Vec::new();
        let name = if self.upstream_model.trim().is_empty() { slug } else { self.upstream_model.trim() };
        if name.len() > 200 || !name.bytes().all(|b| b.is_ascii_graphic()) {
            wrong.push(Field::new("upstream_model", "Write the id that the provider uses, without spaces."));
        }
        if !(0..=1_000).contains(&self.priority) {
            wrong.push(Field::new("priority", "Write a priority from 0 to 1.000. The lowest is asked first."));
        }
        if !(1..=1_000).contains(&self.weight) {
            wrong.push(Field::new("weight", "Write a weight from 1 to 1.000."));
        }
        if !wrong.is_empty() {
            return Err(OpsError::Wrong(wrong));
        }
        check_cost(self.cost.as_ref())?;
        Ok(name.to_owned())
    }
}

/// A served model keeps a route; otherwise every request for it would fail.
fn keeps_a_route(c: &Conn, model: ModelId) -> Result<(), OpsError> {
    let sql = "SELECT m.state, EXISTS (SELECT 1 FROM routes r WHERE r.model_id = m.id AND r.enabled = 1)
               FROM models m WHERE m.id = ?1";
    let (state, has_one): (ModelState, bool) =
        c.prepare_cached(sql)?.query_row([model], |r| Ok((r.get(0)?, r.get(1)?)))?;
    if has_one || state == ModelState::Off {
        return Ok(());
    }
    Err(OpsError::refused(
        "This is the last way to a model that is served. Add another one, or switch the model off first.",
    ))
}

fn doubled(error: rusqlite::Error) -> OpsError {
    match StoreError::from(error) {
        error if error.is_duplicate("routes.upstream_model") => {
            OpsError::wrong("upstream_model", "This provider serves the model under this name already.")
        }
        error => error.into(),
    }
}

fn find(tx: &Tx, route: i64) -> Result<(Model, ProviderId, String), OpsError> {
    let sql = "SELECT model_id, provider_id, upstream_model FROM routes WHERE id = ?1";
    let found = tx.prepare_cached(sql)?.query_row([route], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?;
    let (model, provider, name) = found.ok_or(OpsError::NotFound("The route"))?;
    Ok((Model::find(tx, model)?, provider, name))
}

impl Accounts {
    /// Lets a provider serve a model. Returns the row of the route.
    pub async fn add_route(&self, by: By, new: NewRoute) -> Result<i64, OpsError> {
        self.act(by, move |tx, acting| {
            acting.owner()?;
            let (model, provider) = (Model::find(tx, new.model)?, Provider::find(tx, new.provider)?);
            let name = new.rules.check(&model.slug)?;
            let id = tx
                .prepare_cached(
                    "INSERT INTO routes (model_id, provider_id, upstream_model, priority, weight, enabled, cost)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                )?
                .insert((
                    model.id,
                    provider.id,
                    &name,
                    new.rules.priority,
                    new.rules.weight,
                    new.rules.enabled,
                    cost_json(new.rules.cost.as_ref()).to_string(),
                ))
                .map_err(doubled)?;
            model.touch(tx)?;
            let after = json!({"provider": provider.name, "upstream_model": name, "priority": new.rules.priority});
            acting.log(tx, "route.added", ("model", &model.slug), Told::new(after))?;
            Ok(id)
        })
        .await
    }

    /// Changes a route, or leaves it out for a while.
    pub async fn change_route(&self, by: By, route: i64, change: RouteChange) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            acting.owner()?;
            let (model, provider, old) = find(tx, route)?;
            let name = change.check(&model.slug)?;
            tx.prepare_cached(
                "UPDATE routes SET upstream_model = ?2, priority = ?3, weight = ?4, enabled = ?5, cost = ?6 WHERE id = ?1",
            )?
            .execute((
                route,
                &name,
                change.priority,
                change.weight,
                change.enabled,
                cost_json(change.cost.as_ref()).to_string(),
            ))
            .map_err(doubled)?;
            keeps_a_route(tx, model.id)?;
            model.touch(tx)?;
            let after = json!({
                "upstream_model": name, "priority": change.priority, "weight": change.weight, "enabled": change.enabled,
            });
            let told = Told::change(json!({"provider": provider.0, "upstream_model": old}), after);
            acting.log(tx, "route.changed", ("model", &model.slug), told)
        })
        .await
    }

    /// Takes a route away. Old requests keep the provider they had.
    pub async fn remove_route(&self, by: By, route: i64) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            acting.owner()?;
            let (model, provider, name) = find(tx, route)?;
            tx.prepare_cached("DELETE FROM routes WHERE id = ?1")?.execute([route])?;
            keeps_a_route(tx, model.id)?;
            model.touch(tx)?;
            let before = json!({"provider": provider.0, "upstream_model": name});
            let told = Told { before: Some(before), ..Told::default() };
            acting.log(tx, "route.removed", ("model", &model.slug), told)
        })
        .await
    }
}
