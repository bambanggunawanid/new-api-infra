//! A new key: name, cap, and what it may do (PAR-051 to PAR-055, PAR-061).

use axum::http::StatusCode;
use blance_accounts::{Field, KeyError};
use blance_money::text::rupiah;
use blance_money::{Micros, text};
use blance_shapes::{CapPeriod, NewKey};
use blance_tiles::Slot;
use blance_ui::Section;
use serde::{Deserialize, Serialize};

use super::fields::{Fields, PERIODS, PeriodChoice, Typed, models};
use crate::base::{Asks, Console, Outcome, Proof, Sent, Who as _};

/// What other pages can fill in.
#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Asked {
    name: String,
    cap: String,
    period: String,
}

#[derive(Serialize)]
struct Shown {
    fields: Fields,
    presets: Vec<Preset>,
    /// One tile of the drawings, whole rupiah.
    picture_unit: i64,
    /// The amount in the field for others, and one tile of its own drawing.
    own_idr: Option<i64>,
    own_unit: i64,
    period: String,
    periods: &'static [PeriodChoice],
    /// The part with the limits is open.
    more_open: bool,
    models: Vec<String>,
    next_tile: u32,
    /// What is wrong with more than one field.
    problem: Option<String>,
    proof: Option<Proof>,
}

#[derive(Serialize)]
struct Preset {
    value: i64,
    name: String,
    note: &'static str,
    chosen: bool,
}

pub(super) async fn page(who: Console, Asks(asked): Asks<Asked>) -> Outcome {
    let usual = who.web().store.settings().keys.default_cap_idr.to_string();
    let typed = Typed {
        name: asked.name.chars().take(50).collect(),
        cap: if asked.cap.is_empty() { usual } else { asked.cap.clone() },
        // In the field for other amounts too: the script asks for the drawing of what is written there.
        own: asked.cap,
        period: asked.period,
        ..Typed::default()
    };
    let proof = who.proof_if_older(12 * 60).await?;
    show(&who, StatusCode::OK, typed, &[], None, proof).await
}

pub(super) async fn send(form: Sent<Console, Typed>) -> Outcome {
    let (who, typed) = (form.who, form.fields);
    const WRONG: StatusCode = StatusCode::UNPROCESSABLE_ENTITY;
    let wish = match typed.read(&who.customer().zone, who.web().store.now()) {
        Ok(wish) => wish,
        Err(wrong) => {
            let proof = who.proof_if_older(12 * 60).await?;
            return show(&who, WRONG, typed, &wrong, None, proof).await;
        }
    };
    let new = NewKey {
        name: wish.name,
        cap_idr_micro: Some(wish.cap),
        cap_period: wish.period,
        models: wish.models,
        addresses: wish.addresses,
        expires_at: wish.expires_at,
    };
    match who.web().accounts.create_key(&who.visit, new, form.once).await {
        Ok(made) => {
            let says = match made.key.cap_period {
                CapPeriod::Total => String::new(),
                period => format!(" a {}", period.as_str()),
            };
            let says = format!("{} is ready. It may spend {}{says}.", made.key.name, rupiah(made.key.cap_idr_micro));
            Ok(who.changed(&format!("/app/keys/{}", made.key.id), &says, &made.key.id.to_string()))
        }
        Err(KeyError::AlreadyCreated(Some(id))) => {
            Ok(who.done(&format!("/app/keys/{id}"), "This key was made already."))
        }
        Err(KeyError::AlreadyCreated(None)) => {
            Ok(who.sorry("/app/keys", "That key was made and deleted already. Make another one with a new form."))
        }
        // The page was still open, and a field was changed since the form was sent the first time. What it made exists.
        Err(KeyError::IdempotencyConflict) => {
            let says = "This form has made a key already. Look at your keys, or send it again to make another one.";
            show(&who, WRONG, typed, &[], Some(says.to_owned()), None).await
        }
        Err(KeyError::ConfirmFirst) => {
            let proof = who.ask_proof().await?;
            show(&who, WRONG, typed, &[], None, Some(proof)).await
        }
        Err(KeyError::Wrong(wrong)) => show(&who, WRONG, typed, &wrong, None, None).await,
        Err(error @ (KeyError::TooManyKeys { .. } | KeyError::OnHold | KeyError::TooMany(_))) => {
            show(&who, WRONG, typed, &[], Some(error.to_string()), None).await
        }
        Err(error) => Err(error.into()),
    }
}

/// The smallest of 1, 2, 5, 10 … with which an amount is at most a hundred tiles.
fn tile_of(amount: i64) -> i64 {
    let powers = std::iter::successors(Some(1i64), |power| power.checked_mul(10));
    powers
        .flat_map(|power| [1, 2, 5].map(|step| power.saturating_mul(step)))
        .find(|unit| amount / unit <= 100)
        .unwrap_or(1)
}

async fn show(
    who: &Console,
    status: StatusCode,
    mut typed: Typed,
    wrong: &[Field],
    problem: Option<String>,
    proof: Option<Proof>,
) -> Outcome {
    let customer = who.customer().clone();
    let read =
        move |c: &blance_store::Conn| Ok((models(c, &customer, &[])?, blance_views::tiles_in_use(c, &customer)?));
    let read = who.web().store.read(read).await;
    let (shell, (models, tiles)) = who.page("New key").section(Section::Keys).need("The form", read).await?;
    let amounts: Vec<i64> = who.web().store.settings().keys.presets_idr.iter().copied().take(4).collect();
    let chosen = text::parse_rupiah(&typed.cap).ok().map(|cap| cap.get() / Micros::rupiah(1).get());
    // An amount that came with the address and is not among the choices stands in the field for others.
    if typed.cap != "own" && !chosen.is_some_and(|cap| amounts.contains(&cap)) {
        typed.own = std::mem::replace(&mut typed.cap, "own".to_owned());
    }
    let preset = |&value: &i64| Preset {
        value,
        name: rupiah(Micros::rupiah(value)),
        note: "",
        chosen: typed.cap != "own" && chosen == Some(value),
    };
    let largest = amounts.iter().copied().max().unwrap_or(100_000);
    let own_idr = text::parse_rupiah(&typed.own).ok().map(Micros::whole_rupiah);
    let shown = Shown {
        presets: amounts.iter().map(preset).collect(),
        picture_unit: (largest / 100).max(1),
        own_idr,
        own_unit: tile_of(own_idr.unwrap_or(1)),
        period: typed.period.clone(),
        periods: &PERIODS,
        more_open: typed.limits_something(),
        models,
        next_tile: Slot::free(&tiles.into_iter().map(Slot).collect::<Vec<_>>()).0,
        problem,
        proof,
        fields: typed.shown(wrong),
    };
    Ok(shell.status(status).show("web/keys/new.html", shown).await)
}
