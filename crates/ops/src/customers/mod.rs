//! `/customers`: the list, one customer with everything, and what an operator can do for or against an account
//! (PAR-133 to PAR-140).

mod access;
mod credit;
mod edit;
mod keys;
mod list;
mod page;
mod privacy;
mod state;

use std::sync::Arc;

use axum::Router;
use axum::routing::get;
use blance_accounts::OpsError;
use blance_common::{Id, Usr};
use blance_ui::Section;
use blance_views::Who;
use blance_views::ops::{self, CustomerPage};

use crate::Ops;
use crate::act::{Sheet, Show};
use crate::desk::Desk;
use crate::fault::Fault;

pub(crate) fn routes() -> Router<Arc<Ops>> {
    Router::new()
        .route("/customers", get(list::page))
        .route("/customers/new", get(edit::new).post(edit::new))
        .route("/customers/{id}", get(page::page))
        .route("/customers/{id}/edit", get(edit::edit).post(edit::edit))
        .route("/customers/{id}/limits", get(edit::limits).post(edit::limits))
        .route("/customers/{id}/internal", get(edit::internal).post(edit::internal))
        .route("/customers/{id}/add", get(credit::add).post(credit::add))
        .route("/customers/{id}/take", get(credit::take).post(credit::take))
        .route("/customers/{id}/freeze", get(state::freeze).post(state::freeze))
        .route("/customers/{id}/unfreeze", get(state::unfreeze).post(state::unfreeze))
        .route("/customers/{id}/close", get(state::close).post(state::close))
        .route("/customers/{id}/reopen", get(state::reopen).post(state::reopen))
        .route("/customers/{id}/erase", get(state::erase).post(state::erase))
        .route("/customers/{id}/bar", get(state::bar).post(state::bar))
        .route("/customers/{id}/password-link", get(access::link).post(access::link))
        .route("/customers/{id}/second-factor", get(access::second_factor).post(access::second_factor))
        .route("/customers/{id}/keys/{key}/{change}", get(keys::change).post(keys::change))
        .route("/customers/{id}/privacy", get(privacy::note).post(privacy::note))
        .route("/customers/{id}/export", get(privacy::export).post(privacy::export))
}

/// Reads the id in the address. Anything else is not found.
fn id(text: &str) -> Result<Id<Usr>, Fault> {
    text.parse().map_err(|_| Fault::NotFound)
}

/// The customer an action is about, as they are now.
async fn find(desk: &Desk, text: &str) -> Result<CustomerPage, Fault> {
    let id = id(text)?;
    desk.ask(move |c, op| ops::customer(c, op, id)).await
}

/// What a form is made from when it must not run a second time or beside another one: everything that operators have done to
/// this customer so far. Somebody else may have closed the account, or given them a link that a newer one would kill.
async fn so_far(desk: &Desk, who: &Who) -> Result<i64, Fault> {
    let id = who.id.to_string();
    desk.ask(move |c, _| blance_accounts::operators::newest_change(c, &id)).await
}

/// Staff end only the stops that they have set themselves, so for the others the page says at once whom to ask.
async fn may_lift(desk: &Desk, action: &'static str, kind: &'static str, id: String) -> Result<(), Fault> {
    if desk.is_owner() {
        return Ok(());
    }
    let by = desk.ask(move |c, op| ops::stopped_by(c, op, action, (kind, &id))).await?;
    if by.as_ref() == Some(&desk.visit.operator.name) { Ok(()) } else { Err(OpsError::OwnerOnly.into()) }
}

fn href(id: Id<Usr>) -> String {
    format!("/customers/{id}")
}

/// The form of an action on this customer.
fn sheet(who: &Who, head: impl Into<String>, rest: impl Into<String>) -> Sheet {
    Sheet::new(Section::Customers, (&href(who.id), &who.name), head, rest)
}

fn link(who: &Who) -> Show {
    Show::Link(href(who.id), who.name.clone())
}

/// The customer that somebody typed: a whole user name, a complete address or an id.
pub(crate) async fn resolve(desk: &Desk, typed: &str) -> Result<Option<Who>, Fault> {
    if typed.is_empty() {
        return Ok(None);
    }
    let typed = typed.to_owned();
    desk.ask(move |c, op| ops::find(c, op, &typed)).await
}
