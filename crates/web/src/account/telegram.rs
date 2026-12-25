//! `/app/account/telegram`: a Telegram account that may ask for the balance, get notices and chat within a cap. Both sides
//! agree: Connect in Telegram, Allow here (30-accounts.md 17).

use axum::extract::Path;
use axum::http::StatusCode;
use blance_accounts::KeyError;
use blance_accounts::telegram::LinkView;
use blance_common::{Id, Ms, Tgl};
use blance_money::Micros;
use blance_shapes::CapPeriod;
use blance_store::names::LinkState;
use serde::Serialize;

use super::programs::Question;
use super::{MINUTES, courses, shell};
use crate::base::{Answer, Console, Outcome, Proof, Sent};
use crate::live::{self, View};
use crate::spend::{Spend, SpendField};

const HERE: &str = "/app/account/telegram";
/// Telegram accounts of one customer.
const MOST: usize = 3;

#[derive(Serialize)]
struct Shows {
    /// Somebody pressed Connect in Telegram and waits for Allow.
    claimed: Option<Link>,
    /// The link was made and not used yet.
    offered: Option<Link>,
    linked: Vec<Link>,
    /// Only in the answer that made it: its secret is kept nowhere.
    offer: Option<Offered>,
    /// This service runs no bot.
    is_off: bool,
    has_room: bool,
    #[serde(flatten)]
    spend: SpendField,
    problem: Option<String>,
    proof: Option<Proof>,
}

#[derive(Serialize)]
struct Link {
    id: String,
    /// What the person calls themselves, while they wait for Allow.
    name: String,
    /// Without the @. Empty: they have none.
    username: String,
    /// The key of the bot for this person. The Telegram name is forgotten after Allow, so this tells the links apart.
    key_name: String,
    tile: Option<u32>,
    cap_idr_micro: Micros,
    cap_period: CapPeriod,
    key: Option<String>,
    linked_at: Option<Ms>,
    is_blocked: bool,
}

#[derive(Serialize)]
struct Offered {
    id: String,
    address: String,
    expires_at: Ms,
}

pub(super) async fn page(who: Console) -> Outcome {
    show(&who, &Spend::default(), None, None, false).await
}

/// `POST /app/account/telegram`: a link for the bot, good for ten minutes and once.
pub(super) async fn offer(form: Sent<Console, Spend>) -> Outcome {
    let (who, spend) = (form.who, form.fields);
    let Ok((cap, period)) = spend.read() else { return show(&who, &spend, None, None, true).await };
    match who.web().accounts.offer_telegram(&who.visit, cap, period).await {
        Ok(offer) => {
            let (id, address) = (offer.id.to_string(), offer.address.0);
            let offered = Offered { id, address, expires_at: offer.expires_at };
            show(&who, &spend, Some(offered), None, false).await
        }
        Err(KeyError::ConfirmFirst) => show(&who, &spend, None, None, true).await,
        Err(error @ (KeyError::Wrong(_) | KeyError::TooMany(_) | KeyError::NotOffered(_))) => {
            show(&who, &spend, None, Some(error.to_string()), true).await
        }
        Err(error) => Err(error.into()),
    }
}

fn id(text: &str) -> Result<Id<Tgl>, Answer> {
    text.parse().map_err(|_| Answer::not_found())
}

/// Allow: only now the key is made and anything works.
pub(super) async fn allow(Path(text): Path<String>, form: Sent<Console, ()>) -> Outcome {
    let (who, id) = (form.who, id(&text)?);
    match who.web().accounts.allow_telegram(&who.visit, id).await {
        Ok(()) => Ok(who.done(HERE, "Telegram is connected. You get a mail about it.")),
        Err(KeyError::ConfirmFirst) => show(&who, &Spend::default(), None, None, true).await,
        Err(KeyError::NotFound) => {
            own(&who, id).await?;
            Ok(who.sorry(HERE, "That was too late. Make a new link and press Allow within ten minutes."))
        }
        Err(error @ KeyError::TooMany(_)) => Ok(who.sorry(HERE, &error.to_string())),
        Err(error) => Err(error.into()),
    }
}

/// Refuse, or take back a link that nobody has used.
pub(super) async fn refuse(Path(text): Path<String>, form: Sent<Console, ()>) -> Outcome {
    let (who, id) = (form.who, id(&text)?);
    match who.web().accounts.end_telegram(&who.visit, id).await {
        Ok(()) => Ok(who.done(HERE, "Nothing was connected.")),
        Err(KeyError::NotFound) => {
            own(&who, id).await?;
            Ok(who.done(HERE, "Nothing was connected."))
        }
        Err(error) => Err(error.into()),
    }
}

/// A link of somebody else is not there; one of this account can be over.
async fn own(who: &Console, id: Id<Tgl>) -> Result<(), Answer> {
    if who.web().accounts.had_telegram(who.customer(), id).await? { Ok(()) } else { Err(Answer::not_found()) }
}

pub(super) async fn ask(who: Console, Path(text): Path<String>) -> Outcome {
    let id = id(&text)?;
    let links = who.web().accounts.telegram_links(who.customer()).await?;
    let link = links.iter().find(|link| link.id == id && link.state == LinkState::Linked);
    let key = link.ok_or_else(Answer::not_found)?.key;
    let question = Question {
        head: "Disconnect Telegram?".to_owned(),
        says: vec![
            "The bot tells you nothing any more, and its key is deleted.".to_owned(),
            "You can connect again at any time.".to_owned(),
        ],
        action: format!("{HERE}/{id}/remove"),
        button: "Disconnect",
        keep: HERE,
        slot: courses::pattern_of(&who, key).await?,
    };
    Ok(shell(&who, "Disconnect Telegram").show("web/account/remove.html", question).await)
}

pub(super) async fn remove(Path(text): Path<String>, form: Sent<Console, ()>) -> Outcome {
    let (who, id) = (form.who, id(&text)?);
    who.web().accounts.end_telegram(&who.visit, id).await?;
    Ok(who.done(HERE, "Telegram is disconnected."))
}

async fn show(
    who: &Console,
    spend: &Spend,
    offer: Option<Offered>,
    problem: Option<String>,
    was_sent: bool,
) -> Outcome {
    let live = live::address(who, View::Parts);
    let links = who.web().accounts.telegram_links(who.customer()).await?;
    let is_off = !who.web().accounts.has_bot().await?;
    let one = |state: LinkState| links.iter().find(|link| link.state == state).map(Link::from);
    let mut linked: Vec<Link> = links.iter().filter(|link| link.state == LinkState::Linked).map(Link::from).collect();
    if !linked.is_empty() {
        let keys = courses::keys(who).await?;
        for link in &mut linked {
            if let Some(row) =
                keys.iter().find(|row| link.key.as_ref().is_some_and(|key| *key == row.key.id.to_string()))
            {
                link.key_name.clone_from(&row.key.name);
                link.tile = Some(row.key.tile);
            }
        }
    }
    let shows = Shows {
        claimed: one(LinkState::Claimed),
        offered: one(LinkState::Offered),
        is_off,
        has_room: linked.len() < MOST && !is_off,
        linked,
        offer,
        spend: spend.show(who, who.web().store.settings().telegram.cap_idr),
        problem,
        proof: who.proof_if_older(MINUTES).await?,
    };
    let status = if was_sent { StatusCode::UNPROCESSABLE_ENTITY } else { StatusCode::OK };
    let page = shell(who, "Telegram").status(status).live(live);
    Ok(page.show("web/account/telegram.html", shows).await)
}

impl From<&LinkView> for Link {
    fn from(link: &LinkView) -> Self {
        Self {
            id: link.id.to_string(),
            name: link.name.clone().unwrap_or_default(),
            username: link.username.clone().unwrap_or_default(),
            key_name: "Telegram".to_owned(),
            tile: None,
            cap_idr_micro: link.cap,
            cap_period: link.cap_period,
            key: link.key.map(|key| key.to_string()),
            linked_at: link.linked_at,
            is_blocked: link.is_blocked,
        }
    }
}
