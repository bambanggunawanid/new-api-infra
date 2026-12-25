//! `/find`: one field for pages, customers, payments, requests and models. The script shows it in a window.

use std::sync::Arc;

use axum::Router;
use axum::routing::get;
use blance_common::{Id, OrderId, Req};
use blance_store::StoreError;
use blance_ui::Section;
use blance_views::ops::{self, CustomerFilter};
use serde_json::{Value, json};

use crate::act::rp;
use crate::desk::{Answer, Desk};
use crate::service::href_model;
use crate::today::waiting;
use crate::{Ops, words};

pub(crate) fn routes() -> Router<Arc<Ops>> {
    Router::new().route("/find", get(page))
}

/// Actions that only owners have.
const OWNERS: [&str; 4] = ["/money/codes/new", "/service/providers/new", "/service/models/new", "/operators/invite"];

/// What is done in a hurry, before the pages.
const ACTIONS: [(&str, &str, &str); 8] = [
    ("/service/switches/new?scope=all", "Stop all model requests", "switch kill emergency everything"),
    ("/service/switches/new?scope=provider", "Stop a provider", "switch kill emergency"),
    ("/customers", "Add credit to a customer", "give top up balance"),
    ("/customers/new", "Make a customer by hand", "new account user"),
    ("/money/codes/new", "Make top-up codes", "voucher new"),
    ("/service/providers/new", "Add a provider", "new"),
    ("/service/models/new", "Add a model", "new"),
    ("/operators/invite", "Invite an operator", "staff owner new"),
];

/// Pages, with the words somebody may type for them.
const PAGES: [(&str, &str, &str); 18] = [
    ("/", "Today", "needs you overview start"),
    ("/money", "Payments", "orders money tripay duitku oxapay qris"),
    ("/money?state=needs_review", "Payments to decide", "review orders"),
    ("/money/unknown", "Unknown payments", "lost order restore compare"),
    ("/money/codes", "Top-up codes", "voucher redeem"),
    ("/money/margin", "Margin", "profit cost kept month"),
    ("/customers", "Customers", "accounts users"),
    ("/service/providers", "Providers", "anthropic openai keys upstream"),
    ("/service/models", "Models and prices", "price"),
    ("/service/switches", "Stops", "switch kill emergency pause"),
    ("/service/settings", "Settings", "sign-up limits brand mail welcome"),
    ("/service/health", "Health", "backup disk jobs version schema"),
    ("/log", "Requests of everybody", "log usage"),
    ("/log/credit", "Credit log", "ledger books"),
    ("/log/audit", "What operators did", "audit log chain"),
    ("/log/privacy", "Privacy requests", "export erase 72 hours"),
    ("/operators", "Operators", "staff owner invite"),
    ("/me", "Your sign-in", "password codes sessions theme"),
];

/// Whether somebody has pasted a key. It is not looked up and not shown again (PAR-151).
pub(crate) fn is_key(text: &str) -> bool {
    let long = text.len() >= 24 && !text.contains(' ') && !text.contains('@');
    let starts = ["sk-", "sk_", "blc_", "gsk_", "AIza", "xai-", "BLC-"].iter().any(|p| text.starts_with(p));
    starts
        || (long
            && !["usr_", "req_", "key_"].iter().any(|p| text.starts_with(p))
            && text.bytes().any(|b| b.is_ascii_digit())
            && text.bytes().any(|b| b.is_ascii_uppercase()))
}

fn item(mark: &str, name: &str, note: impl Into<String>, href: impl Into<String>) -> Value {
    json!({"mark": mark, "name": name, "note": note.into(), "href": href.into()})
}

async fn page(desk: Desk) -> Answer {
    let typed = desk.query().get("q").to_owned();
    let is_key = is_key(&typed);
    let q = if is_key { String::new() } else { typed };
    let mut groups = Vec::new();
    if !q.is_empty() {
        let customers = things(&desk, &q).await?;
        if !customers.is_empty() {
            groups.push(json!({"name": "Found", "items": customers}));
        }
        let catalogue = desk.ops.store().catalogue();
        let low = q.to_lowercase();
        let models = catalogue.models.iter().filter(|m| m.slug.to_lowercase().contains(&low)).take(5);
        let models: Vec<Value> =
            models.map(|m| item("M", &m.slug, words::model(m.state).1, href_model(&m.slug))).collect();
        if !models.is_empty() {
            groups.push(json!({"name": "Models", "items": models}));
        }
    }
    // Before anything is typed the window is the fastest way to a repair.
    if q.is_empty() && !is_key {
        let needs = waiting(&desk).await?;
        let needs = needs.iter().filter_map(|need| Some((need, need.href.as_deref()?)));
        // A button that acts at once is a form on Today, so the window leads there.
        let link = |href: &str| if href.ends_with("/test-mail") { "/#needs".to_owned() } else { href.to_owned() };
        let needs: Vec<Value> =
            needs.take(3).map(|(need, href)| item("!", &need.action, &need.head, link(href))).collect();
        if !needs.is_empty() {
            groups.push(json!({"name": "Needs you", "items": needs}));
        }
    }
    let low = q.to_lowercase();
    for (name, mark, list) in [("Do", "+", &ACTIONS[..]), ("Pages", "→", &PAGES[..])] {
        let fits = |(_, name, more): &&(&str, &str, &str)| name.to_lowercase().contains(&low) || more.contains(&low);
        let may = |(href, ..): &&(&str, &str, &str)| desk.is_owner() || !OWNERS.contains(href);
        let items: Vec<Value> =
            list.iter().filter(may).filter(fits).map(|(href, name, _)| item(mark, name, "", *href)).collect();
        if !items.is_empty() {
            groups.push(json!({"name": name, "items": items}));
        }
    }
    let data = json!({"q": q, "is_key": is_key, "groups": groups});
    desk.page(Section::None, "Find or do", "ops/find.html", data).await
}

/// Nothing with this id is an answer here, not an error.
fn there<T>(found: Result<T, StoreError>) -> Result<Option<T>, StoreError> {
    match found {
        Ok(found) => Ok(Some(found)),
        Err(StoreError::NotFound(_)) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Customers, and the one thing whose whole id was typed.
async fn things(desk: &Desk, q: &str) -> Result<Vec<Value>, crate::fault::Fault> {
    let filter = CustomerFilter { text: q.to_owned(), per_page: 8, ..CustomerFilter::default() };
    let (order, request): (Option<OrderId>, Option<Id<Req>>) = (q.to_uppercase().parse().ok(), q.parse().ok());
    let (rows, order, request) = desk
        .ask(move |c, op| {
            let order = order.map(|id| there(ops::order(c, op, id))).transpose()?.flatten();
            let request = request.map(|id| there(ops::request(c, op, id))).transpose()?.flatten();
            Ok((ops::customers(c, op, &filter)?.rows, order, request))
        })
        .await?;
    let mut out = Vec::new();
    if let Some(order) = order {
        let p = &order.row.payment;
        let amount = rp(blance_money::Micros::rupiah(p.amount_idr));
        out.push(item(
            "Rp",
            &p.id.to_string(),
            format!("{amount} of {}", order.row.customer.name),
            format!("/money/{}", p.id),
        ));
    }
    if let Some(request) = request {
        let r = &request.detail.receipt.request;
        out.push(item(
            "R",
            &r.id.to_string(),
            format!("{} of {}", r.model, request.customer.name),
            format!("/log/{}", r.id),
        ));
    }
    out.extend(rows.iter().map(|row| {
        let note = format!("{}, {}", rp(row.balance_idr_micro), words::account(row.state).1.to_lowercase());
        item("C", &row.who.name, note, format!("/customers/{}", row.who.id))
    }));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pasted_key_is_recognised_and_names_are_not() {
        for key in
            ["sk-ant-api03-abc", "sk-blc-7Kq2mZ0aBcDeFgHiJkLmNoPqRsTuVwXyZ012", "gsk_x", "a8F3kL9mQ2xT7vB1nC5dE4gH6j"]
        {
            assert!(is_key(key), "{key}");
        }
        for name in [
            "rina",
            "usr_7Kq2mZ0aBcDeFgHi7Kq2mZ0a",
            "someone.with.a.long.name@example.com",
            "TU-20261223-AB12CD",
            "claude-sonnet-5-6",
        ] {
            assert!(!is_key(name), "{name}");
        }
    }
}
