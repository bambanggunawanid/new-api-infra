//! What a Telegram user asks a model, paid by the key of the link. Limits, caps, countries and stops are those of the model
//! API.

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::HeaderMap;
use blance_accounts::telegram::Guest;
use blance_common::KeyId;
use blance_shapes::Code;
use blance_store::facts;
use serde_json::{Value, json};

use crate::Api;
use crate::answer::{Answer, Refusal, json};
use crate::door::PERSON;
use crate::read;

/// The relay takes at most this much from the bot: pictures and a PDF come along.
const LARGEST: usize = 20 << 20;

/// The person that the header names, and the key that pays for them.
async fn who_asks(api: &Api, headers: &HeaderMap) -> Result<(Guest, KeyId), Refusal> {
    let person = headers.get(PERSON).and_then(|person| person.to_str().ok()).unwrap_or_default();
    let guest = api.guest(person).await?;
    let says = "The key of this bot was deleted. Disconnect Telegram and connect it again.";
    let (key, _) = guest.key.ok_or_else(|| Refusal::with(Code::NotFound, says))?;
    Ok((guest, key))
}

/// `POST /v1/messages`
pub(super) async fn ask(State(api): State<Arc<Api>>, request: Request) -> Answer {
    let (guest, _) = who_asks(&api, request.headers()).await?;
    let body = read::body(request, LARGEST).await?;
    Ok(api.relay.for_telegram(guest.link, body).await)
}

/// `GET /v1/models`: what the key of the link may use at this moment, in the form of the model API. The country is the one of
/// the browser that pressed Allow, for 90 days.
pub(super) async fn models(State(api): State<Arc<Api>>, headers: HeaderMap) -> Answer {
    let (guest, key) = who_asks(&api, &headers).await?;
    let cards = api.store.read(move |c| {
        let allowed = facts::key(c, key)?.models;
        let mut cards = blance_views::models(c, &guest.customer, guest.country)?;
        cards.retain(|card| card.available && allowed.as_ref().is_none_or(|allowed| allowed.contains(&card.id)));
        Ok::<_, blance_store::StoreError>(cards)
    });
    let data: Vec<Value> = cards
        .await?
        .into_iter()
        .map(|card| {
            json!({"type": "model", "id": card.id, "display_name": card.name, "owned_by": card.maker.to_lowercase(),
                   "max_input_tokens": card.context_tokens, "max_tokens": card.max_output_tokens})
        })
        .collect();
    json(&json!({"data": data, "has_more": false}))
}
