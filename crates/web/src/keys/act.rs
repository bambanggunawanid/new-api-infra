//! Pausing, resuming, revealing, deleting (PAR-047, PAR-055, PAR-058, PAR-059).

use axum::http::StatusCode;
use blance_accounts::KeyError;
use blance_common::Key;
use blance_money::text::plural;
use blance_shapes::{KeyChange, KeyState, KeySwitch};
use blance_ui::Section;
use blance_views::KeyRow;
use serde::{Deserialize, Serialize};

use super::{KeyView, page};
use crate::base::{Answer, Console, Named, Outcome, Proof, Sent, Who as _, ticked};

/// One question.
#[derive(Serialize)]
struct Ask {
    head: String,
    says: String,
    action: String,
    button: &'static str,
    danger: bool,
    /// The words of a box, when there is something to choose.
    tick: Option<String>,
    keep: String,
}

#[derive(Serialize)]
struct Shown {
    k: KeyView,
    ask: Ask,
    proof: Option<Proof>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Pause {
    /// The running requests end too.
    #[serde(deserialize_with = "ticked")]
    stop: bool,
}

/// These addresses only take forms. Whoever opens one is meant for the key.
pub(super) async fn back(who: Console, named: Named<Key>) -> Outcome {
    let id = named.id()?;
    Ok(who.go(&format!("/app/keys/{id}")))
}

pub(super) async fn ask_pause(who: Console, named: Named<Key>) -> Outcome {
    let id = named.id()?;
    let row = page::row(&who, id).await?;
    if row.key.state == KeyState::Blocked {
        return Ok(by_us(&who, id));
    }
    let running = u64::from(row.running);
    let ask = Ask {
        head: format!("Pause {}?", row.key.name),
        says: "Requests with this key are refused from then on, and cost nothing. You can resume it at any time."
            .into(),
        action: format!("/app/keys/{id}/pause"),
        button: "Pause the key",
        danger: false,
        tick: (running > 0).then(|| format!("Also stop {} that began before", plural(running, "request", "requests"))),
        keep: format!("/app/keys/{id}"),
    };
    let title = ask.head.clone();
    question(&who, StatusCode::OK, &title, row, ask, None).await
}

pub(super) async fn pause(named: Named<Key>, form: Sent<Console, Pause>) -> Outcome {
    let id = named.id()?;
    let who = form.who;
    let row = page::row(&who, id).await?;
    if row.key.state == KeyState::Blocked {
        return Ok(by_us(&who, id));
    }
    let key = who.web().accounts.pause_key(&who.visit, id, form.fields.stop).await?;
    let says = match row.running {
        0 => String::new(),
        _ if form.fields.stop => " Its running requests are stopped.".to_owned(),
        running => format!(" {} still.", plural(u64::from(running), "request runs", "requests run")),
    };
    let to = who.came_from(&format!("/app/keys/{id}/pause"), &format!("/app/keys/{id}"));
    Ok(who.changed(&to, &format!("{} is paused.{says}", key.name), &id.to_string()))
}

/// A key that we have stopped cannot be paused or resumed by its owner.
fn by_us(who: &Console, id: blance_common::Id<Key>) -> Answer {
    who.sorry(&format!("/app/keys/{id}"), &KeyError::StoppedByUs.to_string())
}

pub(super) async fn resume(named: Named<Key>, form: Sent<Console, ()>) -> Outcome {
    let id = named.id()?;
    let who = form.who;
    let row = page::row(&who, id).await?;
    let to = who.came_from(&format!("/app/keys/{id}/resume"), &format!("/app/keys/{id}"));
    let change = KeyChange { version: row.key.version, switch: Some(KeySwitch::Working), ..KeyChange::default() };
    match who.web().accounts.update_key(&who.visit, id, change).await {
        Ok(key) => {
            let says = match key.state {
                KeyState::AtCap => "It is at its cap, so its requests are still refused.",
                KeyState::Expired => "Its date has passed, so its requests are still refused.",
                _ => "It answers again.",
            };
            Ok(who.changed(&to, &format!("{} is allowed. {says}", key.name), &id.to_string()))
        }
        Err(KeyError::ConfirmFirst) => {
            let ask = Ask {
                head: format!("Resume {}?", row.key.name),
                says: "Its requests are answered again and cost credit. You signed in some time ago, so we ask first."
                    .into(),
                action: format!("/app/keys/{id}/resume"),
                button: "Resume the key",
                danger: false,
                tick: None,
                keep: format!("/app/keys/{id}"),
            };
            confirm(&who, row, ask).await
        }
        Err(error @ (KeyError::StoppedByUs | KeyError::OnHold)) => Ok(who.sorry(&to, &error.to_string())),
        Err(KeyError::VersionConflict) => Ok(who.sorry(&to, "The key was changed at the same moment. Try again.")),
        Err(error) => Err(error.into()),
    }
}

/// Ends what runs with a key that is stopped already.
pub(super) async fn stop(named: Named<Key>, form: Sent<Console, ()>) -> Outcome {
    let id = named.id()?;
    form.who.web().accounts.stop_key_requests(&form.who.visit, id).await?;
    let to = format!("/app/keys/{id}");
    Ok(form.who.done(&to, "The running requests are being stopped. What was written until then is charged."))
}

/// The whole key. It is the answer to the form itself, so it never stands behind an address.
pub(super) async fn reveal(named: Named<Key>, form: Sent<Console, ()>) -> Outcome {
    let id = named.id()?;
    let who = form.who;
    match who.web().accounts.reveal_key(&who.visit, id).await {
        Ok(secret) => page::show(&who, id, 7, Some(secret), false).await,
        Err(KeyError::ConfirmFirst) => {
            let row = page::row(&who, id).await?;
            let ask = Ask {
                head: format!("Reveal {}?", row.key.name),
                says: "Whoever has the whole key can spend up to its cap. It is shown to you and nobody else.".into(),
                action: format!("/app/keys/{id}/reveal"),
                button: "Reveal the key",
                danger: false,
                tick: None,
                keep: format!("/app/keys/{id}"),
            };
            confirm(&who, row, ask).await
        }
        Err(error @ (KeyError::StoppedByUs | KeyError::OnHold | KeyError::NotOffered(_))) => {
            Ok(who.sorry(&format!("/app/keys/{id}"), &error.to_string()))
        }
        Err(error) => Err(error.into()),
    }
}

#[derive(Serialize)]
struct Gone {
    k: KeyView,
}

pub(super) async fn ask_delete(who: Console, named: Named<Key>) -> Outcome {
    let id = named.id()?;
    let row = match page::row(&who, id).await {
        Ok(row) => row,
        Err(answer) => return page::or_deleted(&who, id, answer).await,
    };
    let title = format!("Delete {}", row.key.name);
    let shown = Gone { k: KeyView::new(row, &who.customer().zone) };
    Ok(who.page(&title).section(Section::Keys).show("web/keys/delete.html", shown).await)
}

pub(super) async fn delete(named: Named<Key>, form: Sent<Console, ()>) -> Outcome {
    let id = named.id()?;
    let who = form.who;
    let row = match page::row(&who, id).await {
        Ok(row) => row,
        // The second click of a double click, or another tab.
        Err(answer) => return page::or_deleted(&who, id, answer).await,
    };
    match who.web().accounts.delete_key(&who.visit, id).await {
        Ok(_) => {}
        // Both clicks of a double click have found it.
        Err(KeyError::NotFound) => return page::or_deleted(&who, id, Answer::not_found()).await,
        Err(error) => return Err(error.into()),
    }
    Ok(who.done("/app/keys", &format!("{} is deleted. What it spent stays in your statement.", row.key.name)))
}

/// The question with the field for the password or the code.
async fn confirm(who: &Console, row: KeyRow, ask: Ask) -> Outcome {
    let proof = who.ask_proof().await?;
    question(who, StatusCode::UNPROCESSABLE_ENTITY, "Confirm that it is you", row, ask, Some(proof)).await
}

async fn question(
    who: &Console,
    status: StatusCode,
    title: &str,
    row: KeyRow,
    ask: Ask,
    proof: Option<Proof>,
) -> Outcome {
    let shown = Shown { k: KeyView::new(row, &who.customer().zone), ask, proof };
    Ok(who.page(title).section(Section::Keys).status(status).show("web/keys/ask.html", shown).await)
}
