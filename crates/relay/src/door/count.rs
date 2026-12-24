//! `POST /v1/messages/count_tokens`: the provider's free counter, with a limit of its own (PAR-247).

use std::sync::Arc;

use axum::body::Body;
use blance_shapes::Code;
use blance_store::names::Wire;
use blance_store::switches::{self, Asking};
use blance_wire::Endpoint;
use blance_wire::error::Judged;
use blance_wire::splice::{self, Changes, Identity};
use http::{Method, Response};

use super::answers;
use crate::admit::{CounterFull, Parcel, read};
use crate::ask::Trial;
use crate::flow::{Trail, Visit};
use crate::headers::{self, Extra};
use crate::relay::Relay;
use crate::route::{self, Way};
use crate::trouble::Sent;
use crate::words::{self, Deny};

impl Relay {
    pub(super) async fn count_door(self: Arc<Self>, visit: Visit, body: Body) -> Response<Body> {
        let mut parcel = Parcel::new(body, &visit.headers);
        match self.count_for_customer(&visit, &mut parcel).await {
            Ok(answer) => answer,
            Err(deny) => {
                self.discard(parcel);
                answers::error(&deny.error, visit.dialect, visit.id)
            }
        }
    }

    async fn count_for_customer(self: &Arc<Self>, visit: &Visit, parcel: &mut Parcel) -> Result<Response<Body>, Deny> {
        let busy = || Deny::plain(Code::Busy).after(1);
        let _place = self.places.clone().try_acquire_owned().map_err(|_| busy())?;
        let caller = self.know(visit, false, &mut Trail::default()).await?;
        let settings = self.store.settings();
        self.guests.count_tokens(caller.user, settings.limits.count_per_minute, self.store.now())?;
        let guest = self.guests.get(caller.user, self.store.now());
        let room = self.guests.room(&guest, settings.limits.body_budget_mb);
        let upload =
            read(Endpoint::CountTokens, &visit.headers, parcel, &guest, &self.scanners, room, &self.timer).await?;
        upload.scan.check_unconverted(&upload.bytes)?;

        let catalogue = self.store.catalogue();
        let (model, _) = route::model(&catalogue, &caller, &upload.scan.model, self.store.now())?;
        let tied = upload.scan.tied_to_provider;
        let choices = route::choose(&catalogue, &self.providers, &caller, model, Endpoint::CountTokens, tied)?;
        let choice = choices.list.first().ok_or_else(|| Deny::plain(Code::ModelUnavailable))?;
        let asking = Asking {
            user: caller.user_id,
            key: caller.key_id,
            model: model.id,
            provider: Some(choice.provider),
            country: caller.visitor,
        };
        let standing = self.store.read(move |c| switches::standing(c, &asking)).await;
        if let Some(switch) = standing.map_err(|error| Deny::internal(&error))? {
            let refusal = blance_store::ledger::Refusal::Switched(switch);
            return Err(words::refused(&refusal, caller.may_see_balance(), None, self.store.now()));
        }
        self.guests.may_count_at(&guest, choice.provider, &choice.options, self.store.now()).map_err(
            |full| match full {
                CounterFull::ForAccount(wait) => words::too_much_counting(wait),
                CounterFull::ForAll(wait) => Deny::plain(Code::RateLimited).after(wait),
            },
        )?;

        let profile = self.profile(caller.user, choice).await?;
        // Nothing is put in: this endpoint knows no metadata.
        let changes = Changes {
            model: (choice.model != upload.scan.model).then_some(choice.model.as_str()),
            limit: None,
            identity: Identity { end_user: "", cache_key: "" },
            preset: choice.options.preset,
        };
        let sent = splice::outgoing(&upload.bytes, &upload.scan, &changes);
        let extra = Extra { version: None, count_thinking: false, profile: profile.as_deref() };
        let head = headers::outgoing(&visit.headers, Way::Native, Wire::Anthropic, &extra);
        let Some((key_id, key)) = self.usable_key(choice, &[]) else { return Err(Deny::plain(Code::ModelUnavailable)) };
        let question = (Method::POST, "/v1/messages/count_tokens");
        let said = self.ask(&choice.upstream, question, head, Some(key.expose()), sent.into()).await;
        let said = said.map_err(|_| Deny::plain(Code::ProviderUnreachable))?;
        if said.status.is_success() {
            return Ok(answers::json(200, said.body));
        }
        let error = match self.judged(&said, choice, &visit.id.to_string()).await {
            Judged::Request { status, body: Some(body), retry, .. } => {
                return Ok(answers::passed_on(status, body, retry));
            }
            Judged::Account { error, sign } => {
                let sent = Sent { headers: &visit.headers, query: None, body: &upload.bytes };
                self.account_refused(&choice.upstream, sign, &said.first_words(), &sent);
                error
            }
            Judged::Catalogue { error, .. } => {
                self.unknown_model(choice, &said.first_words());
                error
            }
            Judged::Credential(error) => match self.try_refused_key(choice, key_id).await {
                Trial::Works => error,
                _ => Deny::plain(Code::ModelUnavailable).error,
            },
            Judged::Request { error, .. } | Judged::Busy(error) | Judged::Failed(error) => error,
        };
        Err(error.into())
    }
}
