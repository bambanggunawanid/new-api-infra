//! `/app/account/tokens`: personal tokens for scripts that read the account API, with what they may do and spend
//! (60-clients.md 7.4, 35-security.md 5).

use axum::extract::Path;
use axum::http::StatusCode;
use blance_accounts::KeyError;
use blance_accounts::programs::{NewToken, TokenView};
use blance_common::{Id, Ms, Tok};
use blance_money::Micros;
use blance_shapes::{CapPeriod, Scope};
use serde::{Deserialize, Serialize};

use super::programs::{Program, Question, stopped_words, what_stops};
use super::{Choice, MINUTES, courses, shell};
use crate::base::{Answer, Console, F, Outcome, Proof, Sent, many};
use crate::spend::{Spend, SpendField};

const HERE: &str = "/app/account/tokens";
/// How long a token can live, in days. The usual one is the second.
const DAYS: [(u32, &str); 4] = [(30, "30 days"), (90, "90 days"), (180, "180 days"), (365, "One year")];
const USUAL_DAYS: u32 = 90;

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Typed {
    name: String,
    #[serde(deserialize_with = "many")]
    scopes: Vec<String>,
    #[serde(flatten)]
    spend: Spend,
    days: String,
}

/// The data of `account/token.html`: the list, and the form beside it.
#[derive(Serialize)]
struct Shows {
    live: Vec<Program>,
    ended: Vec<Program>,
    name: F,
    scopes: Vec<ScopeBox>,
    scopes_error: Option<String>,
    #[serde(flatten)]
    spend: SpendField,
    days: String,
    all_days: Vec<Choice>,
    problem: Option<String>,
    proof: Option<Proof>,
    /// Only in the answer that made it.
    made: Option<Made>,
}

#[derive(Serialize)]
struct ScopeBox {
    value: &'static str,
    words: &'static str,
    chosen: bool,
}

#[derive(Serialize)]
struct Made {
    name: String,
    secret: String,
    expires_at: Ms,
}

pub(super) async fn page(who: Console) -> Outcome {
    let typed = Typed { scopes: vec!["account:read".to_owned(), "keys:read".to_owned()], ..Typed::default() };
    show(&who, typed, None, None).await
}

pub(super) async fn create(form: Sent<Console, Typed>) -> Outcome {
    let (who, typed) = (form.who, form.fields);
    let scopes: Vec<Scope> = Scope::ALL.into_iter().filter(|s| typed.scopes.iter().any(|t| t == s.as_str())).collect();
    let (allowance, allowance_period) = if scopes.contains(&Scope::KeysWrite) {
        match typed.spend.read() {
            Ok(spend) => spend,
            Err(_) => return show(&who, typed, Some(KeyError::Wrong(Vec::new())), None).await,
        }
    } else {
        // Without the right to make keys there is nothing it could spend.
        (Micros::ZERO, CapPeriod::Month)
    };
    let days = typed.days.parse().unwrap_or(USUAL_DAYS);
    let new = NewToken { name: typed.name.clone(), scopes, allowance, allowance_period, days };
    match who.web().accounts.create_token(&who.visit, new, form.once).await {
        Ok(token) => {
            let secret = token.secret.expose().clone();
            let made = Made { name: typed.name, secret, expires_at: token.expires_at };
            let blank = Typed { scopes: typed.scopes, ..Typed::default() };
            show(&who, blank, None, Some(made)).await
        }
        Err(KeyError::AlreadyCreated(_)) => {
            Ok(who.sorry(HERE, "That token was made already. It was shown once and cannot be shown again."))
        }
        Err(
            error
            @ (KeyError::ConfirmFirst | KeyError::Wrong(_) | KeyError::TooMany(_) | KeyError::IdempotencyConflict),
        ) => show(&who, typed, Some(error), None).await,
        Err(error) => Err(error.into()),
    }
}

async fn show(who: &Console, typed: Typed, wrong: Option<KeyError>, made: Option<Made>) -> Outcome {
    let all = who.web().accounts.tokens(who.customer()).await?;
    let (live, ended) = all.into_iter().map(Program::from).partition(|token: &Program| token.ended_at.is_none());
    let says = |name: &str| match &wrong {
        Some(KeyError::Wrong(fields)) => fields.iter().find(|field| field.name == name).map(|field| field.says.clone()),
        _ => None,
    };
    let problem = match &wrong {
        Some(KeyError::Wrong(fields)) => {
            fields.iter().find(|field| !matches!(field.name, "name" | "scopes")).map(|field| field.says.clone())
        }
        None | Some(KeyError::ConfirmFirst) => None,
        Some(KeyError::IdempotencyConflict) => Some(
            "This form has made a token already. Look at the list, or send it again to make another one.".to_owned(),
        ),
        Some(error) => Some(error.to_string()),
    };
    let was_sent = wrong.is_some();
    let shows = Shows {
        live,
        ended,
        name: F { error: says("name"), value: typed.name },
        scopes: Scope::ALL.into_iter().map(|scope| scope_box(scope, &typed.scopes)).collect(),
        scopes_error: says("scopes"),
        spend: typed.spend.show(who, who.web().store.settings().device.cap_idr),
        days: if typed.days.is_empty() { USUAL_DAYS.to_string() } else { typed.days },
        all_days: DAYS
            .iter()
            .map(|(days, name)| Choice { value: days.to_string(), name: (*name).to_owned() })
            .collect(),
        problem,
        proof: who.proof_if_older(MINUTES).await?,
        made,
    };
    let status = if was_sent { StatusCode::UNPROCESSABLE_ENTITY } else { StatusCode::OK };
    Ok(shell(who, "Personal tokens").status(status).show("web/account/token.html", shows).await)
}

fn scope_box(scope: Scope, chosen: &[String]) -> ScopeBox {
    let value = scope.as_str();
    ScopeBox { value, words: crate::spend::may(scope), chosen: chosen.iter().any(|text| text == value) }
}

fn id(text: &str) -> Result<Id<Tok>, Answer> {
    text.parse().map_err(|_| Answer::not_found())
}

pub(super) async fn ask(who: Console, Path(text): Path<String>) -> Outcome {
    let id = id(&text)?;
    let all = who.web().accounts.tokens(who.customer()).await?;
    let token = all.into_iter().find(|token| token.id == id && token.ended.is_none());
    let token = token.ok_or_else(Answer::not_found)?;
    let made = token.keys.first().map(|key| key.id);
    let token = Program::from(token);
    let question = Question {
        head: format!("Delete the token {}?", token.name),
        says: vec!["Every script that uses it stops working at once.".to_owned(), what_stops(&token)],
        action: format!("{HERE}/{id}/remove"),
        button: "Delete the token",
        keep: HERE,
        slot: courses::pattern_of(&who, made).await?,
    };
    Ok(shell(&who, "Delete a token").show("web/account/remove.html", question).await)
}

pub(super) async fn remove(Path(text): Path<String>, form: Sent<Console, ()>) -> Outcome {
    let (who, id) = (form.who, id(&text)?);
    who.web().accounts.remove_token(&who.visit, id).await?;
    Ok(who.done(HERE, "The token is deleted, and the keys it made are stopped."))
}

pub(super) async fn stop_keys(Path(text): Path<String>, form: Sent<Console, ()>) -> Outcome {
    let (who, id) = (form.who, id(&text)?);
    let stopped = who.web().accounts.stop_token_keys(&who.visit, id).await?;
    Ok(who.done(HERE, &stopped_words(stopped)))
}

impl From<TokenView> for Program {
    fn from(token: TokenView) -> Self {
        Self {
            id: token.id.to_string(),
            what: format!("blc_pt_…{}", token.last4),
            since: token.created_at,
            used_at: token.last_used_at,
            ends_at: token.expires_at,
            allowance_idr_micro: token.allowance,
            allowance_period: token.allowance_period,
            ..Self::new(token.name, token.keys, token.ended, &token.scopes)
        }
    }
}
