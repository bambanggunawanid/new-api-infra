//! Changing a key: the same fields as for a new one. Only what differs is sent on, so an old amount or date is never
//! altered (PAR-056).

use axum::http::StatusCode;
use blance_accounts::{Field, KeyError};
use blance_common::{Key, Zone};
use blance_money::text::rupiah;
use blance_shapes::KeyChange;
use blance_ui::Section;
use blance_views::KeyRow;
use serde::Serialize;

use super::fields::{Fields, PERIODS, PeriodChoice, Typed, Wish, last_day, models};
use super::{KeyView, page};
use crate::base::{Console, Named, Outcome, Proof, Sent, Who as _};

const CHANGED: &str = "This key was changed somewhere else since you opened this page. Here is how it is now. Nothing of \
                       yours was saved.";

const SAVED: &str = "The changes are saved.";

fn is_nothing(change: &KeyChange, row: &KeyRow) -> bool {
    *change == KeyChange { version: row.key.version, ..KeyChange::default() }
}

#[derive(Serialize)]
struct Shown {
    key: KeyView,
    fields: Fields,
    period: String,
    periods: &'static [PeriodChoice],
    models: Vec<String>,
    problem: Option<String>,
    proof: Option<Proof>,
}

pub(super) async fn page(who: Console, named: Named<Key>) -> Outcome {
    let id = named.id()?;
    let row = page::row(&who, id).await?;
    let typed = Typed::of(&row, &who.customer().zone);
    show(&who, StatusCode::OK, row, typed, &[], None, None).await
}

pub(super) async fn send(named: Named<Key>, form: Sent<Console, Typed>) -> Outcome {
    let id = named.id()?;
    const WRONG: StatusCode = StatusCode::UNPROCESSABLE_ENTITY;
    let (who, typed) = (form.who, form.fields);
    let row = page::row(&who, id).await?;
    let zone = who.customer().zone.clone();
    let to = format!("/app/keys/{id}");
    if typed.version != row.key.version.to_string() {
        return changed_meanwhile(&who, row, typed).await;
    }
    let read = typed.clone().without_old_date(&row, &zone).read(&zone, who.web().store.now());
    let change = match read.and_then(|wish| change(&row, wish, &typed, &zone)) {
        Ok(change) => change,
        Err(wrong) => return show(&who, WRONG, row, typed, &wrong, None, None).await,
    };
    if is_nothing(&change, &row) {
        return Ok(who.done(&to, "Nothing was changed."));
    }
    match who.web().accounts.update_key(&who.visit, id, change).await {
        Ok(key) => Ok(who.changed(&to, SAVED, &key.id.to_string())),
        Err(KeyError::ConfirmFirst) => {
            let proof = who.ask_proof().await?;
            show(&who, WRONG, row, typed, &[], None, Some(proof)).await
        }
        Err(KeyError::Wrong(wrong)) => show(&who, WRONG, row, typed, &wrong, None, None).await,
        Err(KeyError::VersionConflict) => changed_meanwhile(&who, page::row(&who, id).await?, typed).await,
        Err(error @ (KeyError::StoppedByUs | KeyError::OnHold)) => {
            show(&who, WRONG, row, typed, &[], Some(error.to_string()), None).await
        }
        Err(error) => Err(error.into()),
    }
}

/// The key has another version than the form. When it is as it was wished already, this is the same form a second time, for
/// example the second click of a double click. Otherwise the form shows the key as it is now.
async fn changed_meanwhile(who: &Console, row: KeyRow, typed: Typed) -> Outcome {
    let zone = &who.customer().zone;
    let read = typed.clone().without_old_date(&row, zone).read(zone, who.web().store.now());
    if read.and_then(|wish| change(&row, wish, &typed, zone)).is_ok_and(|change| is_nothing(&change, &row)) {
        let id = row.key.id;
        return Ok(who.changed(&format!("/app/keys/{id}"), SAVED, &id.to_string()));
    }
    let now = Typed::of(&row, zone);
    show(who, StatusCode::UNPROCESSABLE_ENTITY, row, now, &[], Some(CHANGED.to_owned()), None).await
}

impl Typed {
    /// A date in the past stays as it is when nobody touched it: only a new one has to lie ahead.
    fn without_old_date(mut self, row: &KeyRow, zone: &Zone) -> Self {
        if row.key.expires_at.is_some_and(|at| last_day(zone, at) == self.expires.trim()) {
            self.expires.clear();
        }
        self
    }
}

/// What differs from the key as it is.
fn change(row: &KeyRow, wish: Wish, typed: &Typed, zone: &Zone) -> Result<KeyChange, Vec<Field>> {
    let key = &row.key;
    let sorted = |list: Option<Vec<String>>| {
        list.map(|mut list| {
            list.sort_unstable();
            list.dedup();
            list
        })
    };
    let mut change = KeyChange { version: key.version, ..KeyChange::default() };
    change.name = (wish.name != key.name).then_some(wish.name);
    change.cap_period = (wish.period != key.cap_period).then_some(wish.period);
    // A cap is shown in whole rupiah. One that was set with less is not altered by saving the form.
    if rupiah(wish.cap) != rupiah(key.cap_idr_micro) {
        if change.cap_period.is_none() {
            above_spent(row, wish.cap).map_err(|says| vec![Field::new("cap", says)])?;
        }
        change.cap_idr_micro = Some(wish.cap);
    }
    let (models, addresses) = (sorted(wish.models), sorted(wish.addresses));
    if models != sorted(key.models.clone()) {
        change.models = Some(models);
    }
    if addresses != sorted(key.addresses.clone()) {
        change.addresses = Some(addresses);
    }
    if typed.expires.trim() != key.expires_at.map(|at| last_day(zone, at)).unwrap_or_default() {
        change.expires_at = Some(wish.expires_at);
    }
    Ok(change)
}

/// PAR-056: below what was spent a cap would only stop the key.
pub(super) fn above_spent(row: &KeyRow, cap: blance_money::Micros) -> Result<(), String> {
    let (spent, held) = (row.key.spent_idr_micro, row.key.held_idr_micro);
    if cap > spent.saturating_add(held) {
        return Ok(());
    }
    let holds =
        if held.is_positive() { format!(" and holds {} for running requests", rupiah(held)) } else { String::new() };
    Err(format!("This key has already spent {}{holds}. Enter a higher cap, or pause the key.", rupiah(spent)))
}

async fn show(
    who: &Console,
    status: StatusCode,
    row: KeyRow,
    typed: Typed,
    wrong: &[Field],
    problem: Option<String>,
    proof: Option<Proof>,
) -> Outcome {
    let (customer, known) = (who.customer().clone(), row.key.models.clone().unwrap_or_default());
    let read = who.web().store.read(move |c| models(c, &customer, &known)).await;
    let title = format!("Change {}", row.key.name);
    let (shell, models) = who.page(&title).section(Section::Keys).need("The form", read).await?;
    let shown = Shown {
        key: KeyView::new(row, &who.customer().zone),
        period: typed.period.clone(),
        periods: &PERIODS,
        models,
        problem,
        proof,
        fields: typed.shown(wrong),
    };
    Ok(shell.status(status).show("web/keys/edit.html", shown).await)
}
