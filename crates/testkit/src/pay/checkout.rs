//! The provider's payment page, so that a browser can go the whole way.

use axum::body::Body;
use http::{Method, Response};
use url::Url;

use super::callback::Callback;
use super::deal::{Deal, PayState};
use super::till::{Books, Provider};
use crate::net::{Call, text_answer};
use std::sync::Arc;

/// `GET /checkout/<reference>` shows the payment, `POST …/pay` and `…/fail` do what their buttons say, tell our side
/// and send the customer back.
pub(super) async fn handle(books: &Arc<Books>, call: &Call) -> Response<Body> {
    let mut parts = call.path.trim_start_matches("/checkout/").splitn(2, '/');
    let reference = parts.next().unwrap_or_default().to_owned();
    let action = parts.next().unwrap_or_default();
    let Some(deal) = books.find(|deal| deal.reference == reference) else {
        return text_answer(404, "text/html; charset=utf-8", "<!doctype html><title>Unknown payment</title>")
            .response();
    };
    let state = match (&call.method, action) {
        (&Method::GET, "") => return text_answer(200, "text/html; charset=utf-8", page(&deal)).response(),
        (&Method::POST, "pay") => PayState::Paid,
        (&Method::POST, "fail") => PayState::Failed,
        _ => return text_answer(404, "text/plain", "Not found").response(),
    };
    books.set(&deal.order, state);
    if let Some(deal) = books.find(|deal| deal.reference == reference) {
        // OxaPay reports only money that arrives.
        if state == PayState::Paid || books.provider != Provider::Oxapay {
            let _ = Callback::new(Arc::clone(books), deal.clone()).try_send().await;
        }
        return text_answer(303, "text/plain", "").header("location", way_back(books, &deal)).response();
    }
    text_answer(500, "text/plain", "The payment is gone").response()
}

/// The return address. Duitku adds what it thinks happened; nobody may believe it.
fn way_back(books: &Books, deal: &Deal) -> String {
    match Url::parse(&deal.return_url) {
        Ok(mut url) if books.provider == Provider::Duitku => {
            let code = if deal.state == PayState::Paid { "00" } else { "02" };
            url.query_pairs_mut()
                .append_pair("merchantOrderId", &deal.order)
                .append_pair("resultCode", code)
                .append_pair("reference", &deal.reference);
            url.into()
        }
        _ => deal.return_url.clone(),
    }
}

fn page(deal: &Deal) -> String {
    // Order numbers and references are plain letters, digits and hyphens; anything else is left out.
    let plain = |text: &str| text.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect::<String>();
    let (order, reference) = (plain(&deal.order), plain(&deal.reference));
    let amount = deal.amount;
    format!(
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><title>Test payment</title><h1>Test payment</h1>\
         <p id=\"order\">{order}</p><p id=\"amount\">{amount}</p>\
         <form method=\"post\" action=\"/checkout/{reference}/pay\"><button id=\"pay\">Pay</button></form>\
         <form method=\"post\" action=\"/checkout/{reference}/fail\"><button id=\"fail\">Let it fail</button></form>"
    )
}
