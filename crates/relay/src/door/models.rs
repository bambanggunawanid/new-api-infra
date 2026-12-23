//! `GET /v1/models`: our own catalogue, as far as this key may use it (PAR-254). One body satisfies both families of SDKs.

use std::sync::Arc;

use axum::body::Body;
use blance_money::Micros;
use blance_shapes::Code;
use blance_store::catalogue::{Catalogue, Model};
use blance_store::names::ModelState;
use blance_wire::error::ApiError;
use blance_wire::models::{Card, list_body, one_body};
use http::Response;

use super::answers;
use crate::admit::Caller;
use crate::flow::{Trail, Visit};
use crate::relay::Relay;
use crate::route::may_serve;

impl Relay {
    pub(super) async fn models_door(self: Arc<Self>, visit: Visit, name: Option<String>) -> Response<Body> {
        // An empty balance does not matter here: whoever adds credit wants to know what for.
        let caller = match self.know(&visit, true, &mut Trail::default()).await {
            Ok(caller) => caller,
            Err(deny) => return answers::error(&deny.error, visit.dialect, visit.id),
        };
        let catalogue = self.store.catalogue();
        let now = self.store.now();
        let may_use = |model: &&Model| {
            model.state != ModelState::Off && model.price_at(now).is_some() && may_use(&catalogue, model, &caller)
        };
        let Some(name) = name else {
            let listed = catalogue.models.iter().filter(|model| model.state == ModelState::On).filter(may_use);
            return answers::json(200, list_body(&listed.map(card).collect::<Vec<_>>()));
        };
        match catalogue.model(&name).filter(may_use) {
            Some(model) => answers::json(200, one_body(&card(model))),
            // Also for models that exist and are not for this key: the list says the same.
            None => {
                let shown: String = name.chars().filter(|c| !c.is_control()).take(100).collect();
                let error = ApiError::new(Code::ModelNotFound, format!("The model '{shown}' does not exist here."));
                answers::error(&error.at("model"), visit.dialect, visit.id)
            }
        }
    }
}

fn may_use(catalogue: &Catalogue, model: &Model, caller: &Caller) -> bool {
    // The same rule as at the reservation: the welcome gift buys only some models.
    let is_gift_only = !caller.has_paid && caller.balance >= Micros::rupiah(1);
    let is_served = model
        .routes
        .iter()
        .filter(|route| route.enabled)
        .any(|route| catalogue.provider(route.provider).is_some_and(|provider| may_serve(provider, caller)));
    is_served && caller.may_use(&model.slug) && (!is_gift_only || model.has("gift"))
}

fn card(model: &Model) -> Card {
    Card {
        id: model.slug.clone(),
        display_name: model.name.clone(),
        owned_by: model.maker.to_lowercase(),
        created_at: model.created_at,
        context_tokens: model.context_tokens,
        max_output: model.max_output,
    }
}
