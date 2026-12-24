//! `/money`: payments, decisions, payments we do not know, top-up codes, margin.

mod codes;
mod list;
mod margin;
mod order;
mod unknown;

use std::sync::Arc;

use axum::Router;
use axum::routing::{get, post};
use blance_accounts::{OpsError, StepUp};
use serde_json::{Value, json};

use crate::Ops;
use crate::act::No;
use crate::desk::Desk;
use crate::fields::Fields;

pub(crate) fn routes() -> Router<Arc<Ops>> {
    Router::new()
        .route("/money", get(list::page))
        .route("/money/compare", get(unknown::compare).post(unknown::compare))
        .route("/money/compare/skip", get(unknown::skip).post(unknown::skip))
        .route("/money/unknown", get(unknown::page))
        .route("/money/unknown/assign", get(unknown::assign).post(unknown::assign))
        .route("/money/unknown/settle", get(unknown::settle).post(unknown::settle))
        .route("/money/codes", get(codes::page))
        .route("/money/codes/new", get(codes::new).post(codes::new))
        .route("/money/codes/file", post(codes::file))
        .route("/money/codes/{id}/{change}", get(codes::change).post(codes::change))
        .route("/money/margin", get(margin::page))
        .route("/money/{order}", get(order::page))
        .route("/money/{order}/decide", post(order::decide))
        .route("/money/{order}/ask", post(order::ask))
        .route("/money/{order}/take-back", get(order::take_back).post(order::take_back))
        .route("/money/{order}/clear-alert", get(order::clear_alert).post(order::clear_alert))
}

/// The pages of this part, for the line of tabs.
fn tabs() -> Value {
    json!([
        {"id": "payments", "href": "/money", "name": "Payments"},
        {"id": "unknown", "href": "/money/unknown", "name": "Unknown payments"},
        {"id": "codes", "href": "/money/codes", "name": "Top-up codes"},
        {"id": "margin", "href": "/money/margin", "name": "Margin"},
    ])
}

/// The proof that `pay` wants: the code of the form, checked and used up now.
async fn step_up(desk: &Desk, form: &Fields) -> Result<StepUp, No> {
    let code = form.some("code").ok_or(OpsError::CodeNeeded)?;
    Ok(desk.ops.accounts.step_up(&desk.visit, code).await?)
}
