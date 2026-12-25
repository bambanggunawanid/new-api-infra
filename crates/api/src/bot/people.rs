//! Links, and what a linked person sees and presses.

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::Uri;
use blance_accounts::telegram::{Guest, LinkError};
use blance_common::{Key, Req};
use blance_shapes::{ApiError, BotFacts, BotHere, Code, GuestChange, LinkCheck, LinkClaim, Page, Ready};
use blance_store::{StoreError, facts};
use serde::de::DeserializeOwned;

use crate::Api;
use crate::account::{balance_of, floor_of, id, usage_of};
use crate::answer::{Answer, Refusal, json, nothing};
use crate::keys::list_of;
use crate::limits::Limit;
use crate::read::{self, At};

/// Codes that lead nowhere, for each Telegram user. After that an hour of silence.
const WRONG_CODES: Limit = Limit { name: "wrong code", most: 5, per: std::time::Duration::from_secs(3_600) };

type Server = State<Arc<Api>>;

/// Who holds the jobs. During a deploy the bot talks to that server.
pub(super) async fn ready(State(api): Server) -> Answer {
    json(&Ready { active: api.store.is_active() })
}

/// Only the bot sends these bodies, so one sentence is enough.
pub(super) async fn body<T: DeserializeOwned>(request: Request) -> Result<T, Refusal> {
    let body = read::body(request, read::JSON).await?;
    serde_json::from_slice(&body).map_err(|error| Refusal::with(Code::InvalidRequest, format!("{error}.")))
}

/// The bot says who it is, and hears what its texts need. Links on the website carry the name of the customers' bot.
pub(super) async fn hello(State(api): Server, request: Request) -> Answer {
    let here: BotHere = body(request).await?;
    match here.bot.as_str() {
        "customer" => match api.accounts.remember_bot(here.username).await {
            Err(StoreError::Refused(_)) => {
                return Err(Refusal::field("username", "This is not the user name of a bot."));
            }
            done => done?,
        },
        "ops" => {}
        _ => return Err(Refusal::field("bot", "bot is customer or ops.")),
    }
    let brand = &api.store.settings().brand;
    json(&BotFacts {
        brand: brand.name.clone(),
        support_email: brand.support_email.clone(),
        ops_url: api.config.ops.to_string(),
    })
}

pub(super) async fn check(State(api): Server, request: Request) -> Answer {
    let ask: LinkCheck = body(request).await?;
    let person = ask.telegram_user_id.to_string();
    api.may_try_codes(&person)?;
    let offer = api.accounts.check_telegram(&ask.code, ask.telegram_user_id).await;
    json(&offer.map_err(|error| api.wrong_code(&person, error))?)
}

/// From here on the bot can ask how the person stands; everything else waits for Allow on the website.
pub(super) async fn claim(State(api): Server, request: Request) -> Answer {
    let claim: LinkClaim = body(request).await?;
    let person = claim.telegram_user_id.to_string();
    api.may_try_codes(&person)?;
    let user = api.accounts.claim_telegram(claim).await;
    json(&user.map_err(|error| api.wrong_code(&person, error))?)
}

impl Api {
    fn may_try_codes(&self, person: &str) -> Result<(), Refusal> {
        self.limits.is_open(WRONG_CODES, person, self.store.now()).map_err(|wait| {
            let says = "Too many links that are not valid. Wait an hour.";
            Refusal::with(Code::TooManyAttempts, says).after(wait)
        })
    }

    fn wrong_code(&self, person: &str, error: LinkError) -> Refusal {
        let says = error.to_string();
        match error {
            LinkError::Store(error) => error.into(),
            LinkError::Unknown => {
                // It is refused in any case; from the fifth on, the next one is not even looked at.
                let _ = self.limits.count(WRONG_CODES, person, self.store.now());
                Refusal::with(Code::NotFound, says)
            }
            LinkError::Barred => Refusal::with(Code::AccountOnHold, says),
        }
    }

    /// The customer behind a Telegram user. Nothing works before the website has said Allow, or while the account is on hold.
    pub(super) async fn guest(&self, person: &str) -> Result<Guest, Refusal> {
        Ok(self.accounts.telegram_guest(number(person)?).await?)
    }
}

fn number(person: &str) -> Result<i64, Refusal> {
    // One person has one spelling: whatever is counted or kept under the text is then kept under the person.
    let number = person.parse().ok().filter(|n: &i64| *n > 0 && n.to_string() == person);
    number.ok_or_else(|| ApiError::with(Code::NotFound, "This is not a Telegram user.").into())
}

/// How the person stands. Also while the link waits for Allow and while the account is on hold: the bot has to say so.
pub(super) async fn user(State(api): Server, At(person): At<String>) -> Answer {
    let user = api.accounts.telegram_user(number(&person)?).await?;
    json(&user.ok_or_else(|| Refusal::with(Code::NotFound, "This Telegram user is not connected."))?)
}

pub(super) async fn change(State(api): Server, At(person): At<String>, request: Request) -> Answer {
    let guest = api.guest(&person).await?;
    let change: GuestChange = body(request).await?;
    api.accounts.change_guest(&guest, change).await?;
    user(State(api), At(person)).await
}

pub(super) async fn leave(State(api): Server, At(person): At<String>) -> Answer {
    api.accounts.leave_telegram(&api.guest(&person).await?).await?;
    nothing()
}

/// The person had blocked the bot and writes again.
pub(super) async fn is_back(State(api): Server, At(person): At<String>) -> Answer {
    api.accounts.telegram_is_back(number(&person)?).await?;
    nothing()
}

pub(super) async fn balance(State(api): Server, At(person): At<String>) -> Answer {
    balance_of(&api.store, &api.guest(&person).await?.customer).await
}

/// What the picture of `/balance` is drawn from.
pub(super) async fn floor(State(api): Server, At(person): At<String>) -> Answer {
    floor_of(&api.store, &api.guest(&person).await?.customer, None).await
}

pub(super) async fn usage(State(api): Server, At(person): At<String>, address: Uri) -> Answer {
    usage_of(&api.store, &api.guest(&person).await?.customer, address.query()).await
}

/// Whether an answer that was cut off was charged. Only for requests of the link's own key: what the customer's other
/// programs do is nothing for a chat.
pub(super) async fn receipt(State(api): Server, At((person, request)): At<(String, String)>) -> Answer {
    let (guest, request) = (api.guest(&person).await?, id::<Req>(&request)?);
    let own = guest.key.map(|(_, key)| key);
    let receipt = api.store.read(move |c| blance_views::receipt(c, &guest.customer, request)).await?;
    if own != Some(receipt.request.key_id) {
        return Err(Refusal::no_such_thing());
    }
    json(&receipt)
}

/// The models that can answer in the chat, with their names and what they read. What the key of the link may not use is not
/// among them; the country is the one of the browser that pressed Allow.
pub(super) async fn models(State(api): Server, At(person): At<String>) -> Answer {
    let guest = api.guest(&person).await?;
    let cards = api.store.read(move |c| {
        let allowed = guest.key.map(|(key, _)| facts::key(c, key)).transpose()?.and_then(|key| key.models);
        let mut cards = blance_views::models(c, &guest.customer, guest.country)?;
        cards.retain(|card| allowed.as_ref().is_none_or(|allowed| allowed.contains(&card.id)));
        Ok::<_, StoreError>(cards)
    });
    json(&Page::whole(cards.await?))
}

pub(super) async fn keys(State(api): Server, At(person): At<String>) -> Answer {
    list_of(&api.store, &api.guest(&person).await?.customer).await
}

pub(super) async fn pause(State(api): Server, At((person, key)): At<(String, String)>) -> Answer {
    let guest = api.guest(&person).await?;
    json(&api.accounts.pause_from_telegram(&guest, id::<Key>(&key)?).await?)
}

/// Takes back this person's own pause of the last 10 minutes. Everything else is resumed on the website.
pub(super) async fn resume(State(api): Server, At((person, key)): At<(String, String)>) -> Answer {
    let (guest, key) = (api.guest(&person).await?, id::<Key>(&key)?);
    let done = api.accounts.undo_pause(&guest, key).await;
    json(&done.map_err(|error| match error {
        blance_accounts::KeyError::ConfirmInBrowser(_) => {
            let says = "This key can no longer be resumed here. Resume it on the website.";
            Refusal::with(Code::ConfirmInBrowser, says).page(api.page_of(key))
        }
        error => error.into(),
    })?)
}
