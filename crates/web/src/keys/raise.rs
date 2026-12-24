//! A higher cap: by one of the amounts, or any (PAR-057). The form sends the new cap itself, so sending it twice raises once.

use axum::http::StatusCode;
use blance_accounts::KeyError;
use blance_common::Key;
use blance_money::Micros;
use blance_money::text::{count, rupiah};
use blance_shapes::{KeyChange, KeyState};
use blance_ui::Section;
use blance_views::KeyRow;
use serde::{Deserialize, Serialize};

use super::edit::above_spent;
use super::fields::{Own, cap};
use super::{KeyView, RaiseChoice, page, raises};
use crate::base::{Asks, Console, Named, Outcome, Proof, Sent, Who as _};

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
pub(super) struct Typed {
    /// The new cap in whole rupiah, or `own`.
    cap: String,
    own: String,
    version: String,
}

#[derive(Serialize)]
struct Shown {
    key: KeyView,
    words: String,
    options: Vec<Choice>,
    own: Own,
    balance_idr_micro: Micros,
    problem: Option<String>,
    proof: Option<Proof>,
}

#[derive(Serialize)]
struct Choice {
    value: i64,
    name: String,
    note: String,
    chosen: bool,
    all_days: String,
}

/// What stands on the page beside the key.
#[derive(Default)]
struct Say {
    /// About the amount.
    error: Option<String>,
    /// About the whole form.
    problem: Option<String>,
    proof: Option<Proof>,
}

pub(super) async fn page(who: Console, named: Named<Key>, Asks(typed): Asks<Typed>) -> Outcome {
    let id = named.id()?;
    let row = page::row(&who, id).await?;
    let proof = who.proof_if_older(12 * 60).await?;
    show(&who, StatusCode::OK, row, &typed, Say { proof, ..Say::default() }).await
}

pub(super) async fn send(named: Named<Key>, form: Sent<Console, Typed>) -> Outcome {
    let id = named.id()?;
    const WRONG: StatusCode = StatusCode::UNPROCESSABLE_ENTITY;
    let (who, typed) = (form.who, form.fields);
    let row = page::row(&who, id).await?;
    let wish = cap(if typed.cap == "own" { &typed.own } else { &typed.cap });
    let to = who.came_from(&format!("/app/keys/{id}/raise"), &format!("/app/keys/{id}"));
    let done = |key: &blance_shapes::Key| {
        let again =
            if row.key.state == KeyState::AtCap && key.state != KeyState::AtCap { " It answers again." } else { "" };
        let says = format!("The cap of {} is {} now.{again}", key.name, rupiah(key.cap_idr_micro));
        who.changed(&to, &says, &key.id.to_string())
    };
    let wish = match wish {
        // The same form a second time.
        Ok(wish) if wish == row.key.cap_idr_micro => return Ok(done(&row.key)),
        Ok(wish) => above_spent(&row, wish).map(|()| wish),
        Err(says) => Err(says),
    };
    let wish = match wish {
        Ok(wish) => wish,
        Err(says) => {
            let proof = who.proof_if_older(12 * 60).await?;
            return show(&who, WRONG, row, &typed, Say { error: Some(says), problem: None, proof }).await;
        }
    };
    let change =
        KeyChange { version: typed.version.parse().unwrap_or(-1), cap_idr_micro: Some(wish), ..KeyChange::default() };
    match who.web().accounts.update_key(&who.visit, id, change).await {
        Ok(key) => Ok(done(&key)),
        Err(KeyError::ConfirmFirst) => {
            let proof = Some(who.ask_proof().await?);
            show(&who, WRONG, row, &typed, Say { proof, ..Say::default() }).await
        }
        Err(KeyError::Wrong(wrong)) => {
            let error = wrong.into_iter().next().map(|field| field.says);
            show(&who, WRONG, row, &typed, Say { error, ..Say::default() }).await
        }
        Err(KeyError::VersionConflict) => {
            let now = page::row(&who, id).await?;
            // Both clicks of a double click were on their way at once.
            if now.key.cap_idr_micro == wish {
                return Ok(done(&now.key));
            }
            let row = now;
            let says =
                "This key was changed somewhere else since you opened the page. Look at its cap and choose again.";
            show(&who, WRONG, row, &typed, Say { problem: Some(says.to_owned()), ..Say::default() }).await
        }
        Err(error @ (KeyError::StoppedByUs | KeyError::OnHold)) => {
            show(&who, WRONG, row, &typed, Say { problem: Some(error.to_string()), ..Say::default() }).await
        }
        Err(error) => Err(error.into()),
    }
}

async fn show(who: &Console, status: StatusCode, row: KeyRow, typed: &Typed, say: Say) -> Outcome {
    let user = who.customer().user;
    let read = who.web().store.read(move |c| blance_store::facts::balance(c, user)).await;
    let title = format!("Raise the cap of {}", row.key.name);
    let (shell, balance) = who.page(&title).section(Section::Keys).need("The form", read).await?;
    let mut options = raises(&row.raises(), row.key.cap_period);
    let wish = cap(&typed.cap).ok().map(|cap| cap.get() / Micros::rupiah(1).get());
    let is_among = wish.is_some_and(|wish| options.iter().any(|option| option.cap == wish));
    // An amount from another page that is no choice here any more stands in the field.
    let is_own = typed.cap == "own" || (!typed.cap.is_empty() && !is_among) || options.is_empty();
    if is_among {
        options.iter_mut().for_each(|option| option.chosen = Some(option.cap) == wish);
    }
    let digits = |rupiah: i64| count(u64::try_from(rupiah).unwrap_or(0));
    let choice = |option: RaiseChoice| Choice {
        value: option.cap,
        name: format!("+ {}", digits(option.add)),
        note: format!("to {}", digits(option.cap)),
        chosen: option.chosen,
        all_days: option.all_days,
    };
    let shown = Shown {
        words: words(&row),
        options: options.into_iter().map(choice).collect(),
        own: Own {
            value: if typed.cap == "own" {
                typed.own.clone()
            } else {
                wish.filter(|_| is_own).map(digits).unwrap_or_default()
            },
            error: say.error,
            chosen: is_own,
        },
        balance_idr_micro: balance.balance_idr_micro,
        problem: say.problem,
        proof: say.proof,
        key: KeyView::new(row, &who.customer().zone),
    };
    Ok(shell.status(status).show("web/keys/raise.html", shown).await)
}

fn words(row: &KeyRow) -> String {
    let key = &row.key;
    let (name, cap) = (&key.name, rupiah(key.cap_idr_micro));
    match key.state {
        KeyState::AtCap if row.stopped_at.is_some() => format!("{name} has spent its {cap}."),
        KeyState::AtCap => format!("{name} has spent {}, more than its cap.", rupiah(key.spent_idr_micro)),
        KeyState::Paused => format!("{name} is paused and stays paused."),
        KeyState::Expired => format!("{name} has expired. It needs a new date as well."),
        _ => format!("{name} has {} of {cap} left.", rupiah(key.left_idr_micro)),
    }
}
