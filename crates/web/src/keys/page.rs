//! One key: how much is left, what it spent, its latest requests, why some failed, what it may do.

use blance_common::{Id, Key, Ms, Secret};
use blance_money::Micros;
use blance_shapes::KeyState;
use blance_ui::Section;
use blance_views::{Cause, Entry, KeyPage, ModelShare};
use serde::{Deserialize, Serialize};

use super::{KeyView, RaiseChoice, raises};
use crate::base::{Answer, Asks, Console, Named, Outcome, Who as _};
use crate::live::{self, View};

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Asked {
    days: String,
}

#[derive(Serialize)]
struct Shown {
    key: KeyView,
    /// Only where the cap is the problem.
    raise: Option<Vec<RaiseChoice>>,
    secret: Option<String>,
    /// It was made a moment ago.
    created: bool,
    days: Vec<Day>,
    spent_idr_micro: Micros,
    models: Vec<ModelShare>,
    /// Refused requests of these days: they belong to no model.
    refused: u64,
    latest: Vec<Entry>,
    failures: Vec<Cause>,
}

#[derive(Serialize)]
struct Day {
    /// `2026-12-23`, for the address of its requests.
    day: String,
    date: Ms,
    amount_idr_micro: Micros,
}

pub(super) async fn page(who: Console, named: Named<Key>, Asks(asked): Asks<Asked>) -> Outcome {
    let id = named.id()?;
    let shown = async {
        let fresh = who.web().accounts.fresh_key(&who.visit, id).await?;
        show(&who, id, if asked.days == "30" { 30 } else { 7 }, fresh, true).await
    };
    match shown.await {
        Err(answer) => or_deleted(&who, id, answer).await,
        shown => shown,
    }
}

/// The page, with the whole key when that is given. `live`: it follows what happens. The answer to a form does not,
/// because asking for it again would send the form again.
pub(super) async fn show(who: &Console, id: Id<Key>, days: u32, secret: Option<Secret<String>>, live: bool) -> Outcome {
    let customer = who.customer().clone();
    let shell = who.page("Key").section(Section::Keys);
    let shell = if live { shell.live(live::address(who, View::Whole)) } else { shell };
    let read = who.web().store.read(move |c| blance_views::key(c, &customer, id, days)).await;
    let (shell, page) = shell.need("This key", read).await?;
    let shell = shell.title(&page.row.key.name);
    Ok(shell.show("web/keys/key.html", shown(who, page, secret, live)).await)
}

fn shown(who: &Console, page: KeyPage, secret: Option<Secret<String>>, created: bool) -> Shown {
    let KeyPage { row, days, period_spent_idr_micro, models, latest, failures, raise, .. } = page;
    let needs_more = matches!(row.key.state, KeyState::AtCap | KeyState::NearCap);
    let refused = days.iter().map(|day| day.refused).sum();
    let days = days.into_iter().map(|day| Day {
        day: day.date,
        date: day.starts_at,
        amount_idr_micro: day.usage.cost_idr_micro,
    });
    Shown {
        raise: (needs_more && !raise.is_empty()).then(|| raises(&raise, row.key.cap_period)),
        created: created && secret.is_some(),
        secret: secret.map(|secret| secret.expose().clone()),
        // A key that was never used has no days to show.
        days: if period_spent_idr_micro.is_positive() { days.collect() } else { Vec::new() },
        spent_idr_micro: period_spent_idr_micro,
        models,
        refused,
        latest: latest.into_iter().filter(|entry| !is_running(entry)).collect(),
        failures,
        key: KeyView::new(row, &who.customer().zone),
    }
}

/// What still runs has no cost and no end to show in a row.
fn is_running(entry: &Entry) -> bool {
    matches!(entry, Entry::Request(line) if line.request.state == blance_shapes::RequestState::Running)
}

/// What to say instead of "not found" about a key of this customer that is deleted: the list, with a sentence. When there
/// never was one with this id, or it belongs to somebody else, `answer` stays. Ask only after the key was not found: it
/// may be deleted at any moment.
pub(super) async fn or_deleted(who: &Console, id: Id<Key>, answer: Answer) -> Outcome {
    if !answer.is_missing() {
        return Err(answer);
    }
    let customer = who.customer().clone();
    let name = who.web().store.read(move |c| blance_views::deleted_key(c, &customer, id)).await?.ok_or(answer)?;
    Ok(who.done("/app/keys", &format!("{name} is deleted. What it spent stays in your statement.")))
}

/// A key of this customer as a form needs it, or 404.
pub(super) async fn row(who: &Console, id: Id<Key>) -> Result<blance_views::KeyRow, Answer> {
    let customer = who.customer().clone();
    Ok(who.web().store.read(move |c| blance_views::key(c, &customer, id, 1)).await?.row)
}
