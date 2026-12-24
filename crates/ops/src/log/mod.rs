//! `/log`: requests of everybody, credit, what operators did, privacy requests (PAR-162, accounts.md 7.3 and 11).

mod audit;
mod credit;
mod privacy;
mod requests;
mod sentences;

use std::sync::Arc;

use axum::Router;
use axum::routing::get;
use serde_json::{Value, json};

use crate::Ops;
pub(crate) use credit::row as ledger_row;
pub(crate) use requests::{causes, row as request_row};

pub(crate) fn routes() -> Router<Arc<Ops>> {
    Router::new()
        .route("/log", get(requests::page))
        .route("/log/credit", get(credit::page))
        .route("/log/audit", get(audit::page))
        .route("/log/privacy", get(privacy::page))
        .route("/log/privacy/{row}", get(privacy::answer).post(privacy::answer))
        .route("/log/{request}", get(requests::one))
}

fn tabs() -> Value {
    json!([
        {"id": "requests", "href": "/log", "name": "Requests"},
        {"id": "credit", "href": "/log/credit", "name": "Credit"},
        {"id": "audit", "href": "/log/audit", "name": "What operators did"},
        {"id": "privacy", "href": "/log/privacy", "name": "Privacy requests"},
    ])
}
