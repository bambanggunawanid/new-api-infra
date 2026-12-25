//! `/money`: all payments, the newest first (PAR-122, PAR-126).

use blance_shapes::OrderState;
use blance_store::names::PayProvider;
use blance_ui::Section;
use blance_views::Cursor;
use blance_views::ops::{self, OrderFilter, OrderRow};
use serde_json::{Value, json};

use super::tabs;
use crate::act::{Choice, rp};
use crate::desk::{Answer, Desk};
use crate::fields::address;
use crate::words;

const PER_PAGE: usize = 50;

pub(super) async fn page(desk: Desk) -> Answer {
    if let Some(back) = desk.without_key("/money") {
        return back;
    }
    let query = desk.query().clone();
    let (view, provider, text) = (query.get("state"), query.get("provider"), query.get("q"));
    let filter = OrderFilter {
        state: OrderState::parse(view),
        alert: view == "alert",
        provider: PayProvider::parse(provider),
        text: text.to_owned(),
    };
    let after = Cursor::parse(query.get("cursor"));
    let is_first = after.is_none();
    let (part, money, tasks) = desk
        .ask(move |c, op| {
            Ok((ops::orders(c, op, &filter, after.as_ref(), PER_PAGE)?, ops::money(c, op)?, ops::waiting(c, op)?))
        })
        .await?;
    let count = |is: fn(&ops::Task) -> bool| tasks.iter().filter(|task| is(task)).count();
    let review = count(|t| matches!(t, ops::Task::OrderReview { .. }));
    let alerts = count(|t| matches!(t, ops::Task::OrderAlert { .. }));
    let with = |state: &str, cursor: &str| {
        address("/money", &[("state", state), ("provider", provider), ("q", text), ("cursor", cursor)])
    };
    let segment = |state: &str, name: &str, note: usize| {
        let note = if note == 0 { String::new() } else { note.to_string() };
        json!({"href": with(state, ""), "name": name, "note": note, "on": view == state})
    };
    let providers = std::iter::once(Choice::new("", "Every provider"))
        .chain(PayProvider::ALL.iter().map(|p| Choice::new(p.as_str(), words::pay_provider(*p))));
    let states = std::iter::once(Choice::new("", "Every state"))
        .chain([("needs_review", "To decide"), ("alert", "With an alert")].map(|(v, n)| Choice::new(v, n)))
        .chain(
            [
                (OrderState::Pending, "Waiting for payment"),
                (OrderState::Credited, "Credit added"),
                (OrderState::Expired, "Expired"),
                (OrderState::Cancelled, "Cancelled"),
                (OrderState::Failed, "Failed"),
                (OrderState::Closed, "Closed"),
                (OrderState::Reversed, "Reversed"),
            ]
            .map(|(state, name)| Choice::new(state.as_str(), name)),
        );
    let today = &money[0];
    let finding = match today.credited {
        0 => "Nothing came in today.".to_owned(),
        _ => format!("{} came in today.", rp(today.came_in_idr_micro)),
    };
    let rest = match review + alerts {
        0 => "No payment needs you.".to_owned(),
        1 => "1 payment needs you.".to_owned(),
        n => format!("{n} payments need you."),
    };
    let data = json!({
        "tabs": tabs(), "finding": finding, "rest": rest,
        "sums": money.iter().map(|m| json!({
            "name": match m.days { 1 => "Today".to_owned(), n => format!("{n} days") },
            "started": m.started, "credited": m.credited, "came_in_idr_micro": m.came_in_idr_micro,
            "fees_idr_micro": m.fees_idr_micro, "taken_back_idr_micro": m.taken_back_idr_micro,
        })).collect::<Vec<_>>(),
        "views": [
            segment("", "All", 0), segment("needs_review", "To decide", review), segment("alert", "With an alert", alerts),
        ],
        "states": states.collect::<Vec<_>>(), "state": view,
        "providers": providers.collect::<Vec<_>>(), "provider": provider, "q": text,
        "is_filtered": !(view.is_empty() && provider.is_empty() && text.is_empty()),
        "rows": part.rows.iter().map(row).collect::<Vec<_>>(),
        "newer": (!is_first).then(|| with(view, "")),
        "older": part.next.map(|cursor| with(view, &cursor.to_string())),
    });
    desk.page(Section::Money, "Money", "ops/money/list.html", data).await
}

/// A payment in a list, here and on the page of a customer.
pub(crate) fn row(order: &OrderRow) -> Value {
    let p = &order.payment;
    json!({
        "id": p.id, "state": p.state, "partly": p.partly, "amount_idr": p.amount_idr,
        "arrived_idr": order.received_idr.filter(|came| *came != p.amount_idr),
        "method": words::method(p.method, p.channel.as_deref()), "provider": words::pay_provider(p.provider),
        "customer": order.customer, "at": p.started_at, "alert": order.alert,
    })
}
