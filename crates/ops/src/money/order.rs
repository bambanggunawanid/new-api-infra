//! `/money/{order}`: everything about one payment, and what an operator can do with it (PAR-127 to PAR-132).

use axum::extract::Path;
use blance_accounts::{Field, OpsError};
use blance_common::OrderId;
use blance_money::{Micros, text};
use blance_pay::{Decision, Order, OrderFile, Outcome};
use blance_shapes::OrderState;
use blance_store::names::LedgerKind;
use blance_ui::Section;
use blance_views::ops::{self, OrderPage};
use http::StatusCode;
use serde_json::{Value, json};

use super::step_up;
use crate::act::{Done, Input, No, Review, Sheet, amount, checked, rp, run};
use crate::desk::{Answer, Desk};
use crate::fault::Fault;
use crate::fields::Fields;
use crate::words;

/// Reads the number in the address. Anything else is not found.
fn number(text: &str) -> Result<OrderId, Fault> {
    text.parse().map_err(|_| Fault::NotFound)
}

async fn read(desk: &Desk, id: OrderId) -> Result<(OrderPage, OrderFile), Fault> {
    let page = desk.ask(move |c, op| ops::order(c, op, id)).await?;
    Ok((page, desk.ops.pay.file(id, &desk.visit).await?))
}

const fn may_decide(state: OrderState) -> bool {
    matches!(state, OrderState::NeedsReview | OrderState::Expired | OrderState::Closed)
}

/// The panel beside the facts: the form, the review, or a sentence.
#[derive(Default)]
struct Panel {
    review: Value,
    decision: String,
    linked: String,
    note: String,
    note_error: Option<String>,
    error: Option<String>,
    code_error: Option<String>,
    /// The form that was sent: after a failure the same one goes out again, so that a double click decides once.
    once: Option<String>,
}

pub(super) async fn page(desk: Desk, Path(id): Path<String>) -> Answer {
    show(&desk, number(&id)?, StatusCode::OK, Panel::default()).await
}

/// The credit that a decision gives, in whole rupiah.
fn given(order: &Order, decision: &str) -> i64 {
    match decision {
        "whole" => order.rupiah,
        "arrived" => order.arrived().unwrap_or(0),
        _ => 0,
    }
}

pub(super) async fn decide(desk: Desk, Path(id): Path<String>) -> Answer {
    let id = number(&id)?;
    let form = desk.around.form.clone().unwrap_or_default();
    let (page, file) = read(&desk, id).await?;
    let order = &file.order;
    let (decision, linked) = (form.get("decision"), form.get("linked"));
    let mut panel = Panel {
        decision: decision.to_owned(),
        linked: linked.to_owned(),
        note: form.get("note").to_owned(),
        ..Panel::default()
    };
    if form.get("go") == "back" {
        return show(&desk, id, StatusCode::OK, panel).await;
    }
    let wrong = StatusCode::UNPROCESSABLE_ENTITY;
    // What arrived decides which part would be a gift. When more came in by now, the question is another one.
    let arrived = order.arrived().map(|idr| idr.to_string()).unwrap_or_default();
    if form.get("arrived") != arrived || !form.has("arrived") {
        panel.error =
            Some("This payment has changed since you opened it. Nothing was done now. This is how it is.".to_owned());
        return show(&desk, id, StatusCode::CONFLICT, panel).await;
    }
    if !matches!(decision, "whole" | "close") && !(decision == "arrived" && order.arrived().is_some()) {
        panel.error = Some("Choose what to credit.".to_owned());
        return show(&desk, id, wrong, panel).await;
    }
    if panel.note.chars().count() < 3 {
        panel.note_error = Some("Write a note of at least 3 characters.".to_owned());
        return show(&desk, id, wrong, panel).await;
    }
    let credit = given(order, decision);
    let unconfirmed = credit - credit.min(order.arrived().unwrap_or(0));
    let name = &page.row.customer.name;
    let sum = rp(Micros::rupiah(credit));
    let entry = page.by_hand.iter().find(|entry| entry.id.to_string() == linked);
    panel.review = json!({
        "head": if decision == "close" { "Close this payment without credit?".to_owned() } else { format!("Add {sum} to {name}?") },
        "button": if decision == "close" { "Close the payment".to_owned() } else { format!("Add {sum}") },
        "credit_idr": credit, "arrived_idr": order.arrived(), "is_close": decision == "close",
        "linked_words": entry.map(|e| format!("{} added by {}", rp(e.amount_idr_micro), words::actor(&e.actor))),
        "why": (unconfirmed > 0).then(|| match order.arrived() {
            None => "Asked because no payment is recorded for this order.".to_owned(),
            Some(_) => format!("Asked because {} of it did not arrive.", rp(Micros::rupiah(unconfirmed))),
        }),
    });
    if form.get("go") != "do" {
        return show(&desk, id, StatusCode::OK, panel).await;
    }
    match act(&desk, id, &form, unconfirmed > 0).await {
        Ok(order) => {
            let said = match order.state {
                OrderState::Closed => "The payment is closed. No credit was added.".to_owned(),
                _ => format!("{} was added to {name}.", rp(order.credited)),
            };
            desk.go(&format!("/money/{id}"), said)
        }
        Err(No::Fault(fault)) => Err(fault),
        Err(no) => {
            panel.once = form.some("_once");
            match no {
                No::Code(says) => panel.code_error = Some(says),
                No::Says(_, says) => panel.error = Some(says),
                No::Fields(fields) => panel.error = fields.into_iter().next().map(|field| field.says),
                No::Fault(_) => {}
            }
            show(&desk, id, wrong, panel).await
        }
    }
}

async fn act(desk: &Desk, id: OrderId, form: &Fields, needs_code: bool) -> Result<Order, No> {
    let decision = match form.get("decision") {
        "whole" => Decision::Whole,
        // The amount that stood on the page: when more has arrived by now, nothing happens.
        "arrived" => Decision::Arrived { rupiah: form.get("arrived").parse().unwrap_or(0) },
        _ => Decision::Close { linked: form.get("linked").parse().ok() },
    };
    let proof = if needs_code { Some(step_up(desk, form).await?) } else { None };
    let once = form.get("_once");
    Ok(desk.ops.pay.decide(id, decision, form.get("note"), &desk.visit, proof, once).await?)
}

async fn show(desk: &Desk, id: OrderId, status: StatusCode, panel: Panel) -> Answer {
    let (page, file) = read(desk, id).await?;
    let (order, p) = (&file.order, &page.row.payment);
    // Only what does not fit is written down apart: a payment that the provider confirmed arrived as it was asked.
    let entry = page.ledger.iter().find(|entry| entry.kind == LedgerKind::Topup);
    let is_confirmed = entry.is_some_and(|entry| entry.actor.starts_with("payment:"));
    let arrived = order.arrived().or_else(|| is_confirmed.then_some(order.rupiah));
    // Somebody has added the credit without any recorded money.
    let by_hand = entry.filter(|_| arrived.is_none()).map(|entry| words::actor(&entry.actor));
    let asked = Micros::rupiah(order.rupiah);
    let alert = order.alert.as_deref().map(words::text);
    let is_owner = desk.is_owner();
    let (finding, rest) = match (panel.review["head"].as_str(), &alert) {
        (Some(question), _) => (question.to_owned(), String::new()),
        (None, Some(alert)) => alerted(order, alert),
        (None, None) => headline(order, arrived),
    };
    let left = order.left();
    let decision = if panel.decision.is_empty() {
        // Exactly what came in is the usual answer; without a recorded payment nothing is chosen.
        if arrived.is_some_and(|came| came > 0) { "arrived".to_owned() } else { String::new() }
    } else {
        panel.decision
    };
    let data = json!({
        "o": {
            "id": id, "state": order.state, "partly": p.partly, "reason": order.review.map(|r| r.says()),
            "alert_more": alert.as_deref().and_then(|alert| alert.split_once('\n')).map(|(_, more)| more),
            "has_alert": alert.is_some(), "by_hand": by_hand, "amount_idr": order.rupiah, "arrived_idr": arrived,
            "fee_idr_micro": order.fee, "credited_idr_micro": order.credited, "taken_back_idr_micro": order.taken_back,
            "method": words::method(order.method, order.channel.as_deref()), "started_at": order.created_at,
            "expires_at": order.expires_at, "credited_at": order.credited_at,
            "provider": words::pay_provider(order.provider), "is_sandbox": page.facts.sandbox,
            "provider_ref": order.provider_ref, "provider_state": order.provider_state, "checked_at": order.checked_at,
            "last_error": order.last_error.as_deref().map(words::text), "country": order.country, "contact": contact(&file),
            "customer": {
                "id": page.row.customer.id, "name": page.row.customer.name, "balance_idr_micro": page.balance_idr_micro,
            },
        },
        "finding": finding, "rest": rest, "tile_idr": tile(order.rupiah.max(arrived.unwrap_or(0))),
        "trail": file.events.iter().map(|e| json!({
            "at": e.at, "what": e.to.map_or("Noted", words::order_moved), "by": words::actor(&e.actor), "note": words::text(&e.note),
        })).collect::<Vec<_>>(),
        "messages": file.messages.iter().map(|m| json!({
            "at": m.at, "kind": message(&m.kind), "body": serde_json::to_string_pretty(&m.body).unwrap_or_default(),
        })).collect::<Vec<_>>(),
        "ledger": page.ledger.iter().map(crate::log::ledger_row).collect::<Vec<_>>(),
        "by_hand": page.by_hand.iter().map(|e| json!({
            "id": e.id.to_string(), "amount_idr_micro": e.amount_idr_micro, "at": e.at, "by": words::actor(&e.actor),
        })).collect::<Vec<_>>(),
        "recorded_idr": order.arrived(), "may_decide": may_decide(order.state), "is_closed": order.state == OrderState::Closed,
        "may_take_back": left.is_positive() && is_owner, "left_idr_micro": left,
        // Nothing waits here: the form is there for whoever wants to give the credit after all.
        "is_folded": order.state != OrderState::NeedsReview && panel.review.is_null() && status == StatusCode::OK,
        "closed_words": closed_words(order.state, asked),
        "form_data": {
            "decision": decision, "linked": panel.linked, "note": {"value": panel.note, "error": panel.note_error},
        },
        "review": panel.review, "error": panel.error, "code_error": panel.code_error, "once": panel.once,
    });
    desk.page_as(status, Section::Money, &id.to_string(), "ops/money/order.html", data).await
}

fn contact(file: &OrderFile) -> Value {
    let email = Some(file.contact.email.as_str()).filter(|email| !email.is_empty());
    json!([email, file.contact.phone.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(", "))
}

/// The first line answers what happened to the money.
fn headline(order: &Order, arrived: Option<i64>) -> (String, String) {
    let (head, rest) = finding(order, arrived);
    (head, rest.to_owned())
}

/// While an alert stands, it is what the page is about.
fn alerted(order: &Order, alert: &str) -> (String, String) {
    let first = alert.lines().next().unwrap_or_default().trim_end_matches('.');
    let rest = match (order.credited.is_positive(), order.left()) {
        (false, _) => "No credit was added, so nothing is owed.".to_owned(),
        (true, left) if left.is_positive() => format!("The credit of {} is still on the account.", rp(left)),
        (true, _) => "The credit was taken back already.".to_owned(),
    };
    (format!("{first}."), rest)
}

fn finding(order: &Order, arrived: Option<i64>) -> (String, &'static str) {
    let (asked, came) = (rp(Micros::rupiah(order.rupiah)), arrived.map(|idr| rp(Micros::rupiah(idr))));
    match (order.state, came) {
        (OrderState::NeedsReview | OrderState::Expired | OrderState::Closed, Some(came))
            if arrived != Some(order.rupiah) =>
        {
            (format!("{came} arrived for a {asked} order."), rest(order.state))
        }
        (OrderState::NeedsReview, _) => (format!("A payment of {asked} waits for you."), rest(order.state)),
        (OrderState::Created | OrderState::Pending, _) => (format!("{asked} is not paid yet."), ""),
        (OrderState::Credited, _) => (format!("{} was added.", rp(order.credited)), ""),
        (OrderState::Reversed, _) => (format!("{} was taken back.", rp(order.taken_back)), ""),
        (OrderState::Expired, _) => (format!("{asked} was never paid."), "The time to pay is over."),
        (OrderState::Cancelled, _) => (format!("{asked}, cancelled by the customer."), ""),
        (OrderState::Failed, _) => (format!("The payment of {asked} failed."), ""),
        (OrderState::Closed, _) => (format!("{asked}, closed without credit."), ""),
    }
}

const fn rest(state: OrderState) -> &'static str {
    match state {
        OrderState::NeedsReview => "Decide what to credit.",
        OrderState::Closed => "It is closed without credit.",
        _ => "",
    }
}

fn closed_words(state: OrderState, asked: Micros) -> String {
    match state {
        OrderState::Created | OrderState::Pending => {
            format!("The customer still has time to pay. When {} arrives, it is added by itself.", rp(asked))
        }
        OrderState::Credited => "The credit is on the account. It can be taken back, as far as the customer has not spent it.".to_owned(),
        OrderState::Failed | OrderState::Cancelled => {
            "Money that arrives late is added by itself. Ask the provider again when the customer says that they have paid.".to_owned()
        }
        OrderState::Reversed => "What is left of it can be taken back too.".to_owned(),
        _ => String::new(),
    }
}

/// One tile of the drawing: an order fills 40 to 100 of them.
fn tile(rupiah: i64) -> i64 {
    [100, 200, 500, 1_000, 2_000, 5_000, 10_000, 20_000, 50_000, 100_000]
        .into_iter()
        .find(|unit| rupiah / unit <= 100)
        .unwrap_or(1_000_000)
}

fn message(kind: &str) -> String {
    let (name, what) = kind.split_once(':').unwrap_or((kind, ""));
    let name = match name {
        "create" => "Answer when the payment was made",
        "status" => "Answer about its state",
        "callback" => "Message from the provider",
        other => other,
    };
    if what.is_empty() { name.to_owned() } else { format!("{name}, {what}") }
}

pub(super) async fn ask(desk: Desk, Path(id): Path<String>) -> Answer {
    let id = number(&id)?;
    let (is_good, says) = match desk.ops.pay.recheck(id, &desk.visit).await? {
        Outcome::Credited => (true, "The money has arrived, and the credit was added."),
        Outcome::Review => (true, "Money arrived, but something does not fit. Decide what to credit."),
        Outcome::Waiting => (true, "Nothing has arrived yet."),
        Outcome::Expired => (true, "Nothing arrived in time. The payment has expired."),
        Outcome::Failed => (true, "The provider says that the payment failed."),
        Outcome::Alert => (true, "The provider says something new. Read the alert."),
        Outcome::Unchanged => (true, "The provider says nothing new."),
        Outcome::OtherPayment => (false, "The provider answered about another payment. Nothing was changed."),
        Outcome::Busy => (false, "Somebody else is asking right now. Try again in a moment."),
        Outcome::NotConnected => (false, "The keys of this provider are not in the settings any more."),
        Outcome::NoReference => (false, "The provider never gave a number for this payment, so it cannot be asked."),
        Outcome::NoAnswer { outage: true } => (false, "The provider does not answer. Try again later."),
        Outcome::NoAnswer { outage: false } => (false, "The provider gave no useful answer. The trail has it."),
    };
    let page = format!("/money/{id}");
    if is_good { desk.go(&page, says) } else { desk.go_wrong(&page, says) }
}

pub(super) async fn take_back(desk: Desk, Path(id): Path<String>) -> Answer {
    let id = number(&id)?;
    let (page, file) = read(&desk, id).await?;
    let (order, name) = (&file.order, &page.row.customer.name);
    let (left, free, balance) = (order.left(), page.free_idr_micro, page.balance_idr_micro);
    if !left.is_positive() {
        return Err(OpsError::Refused("Nothing of this payment’s credit is left to take back.".to_owned()).into());
    }
    let most = if left < free { left } else { free };
    let back = (format!("/money/{id}"), id.to_string());
    let sheet = Sheet::new(Section::Money, (&back.0, &back.1), format!("Take credit back from {name}"), "")
        .fact("Credit of this payment", left)
        .fact("Balance", balance)
        .fact("Free now", free)
        .ask(
            Input::amount("amount", "How much?")
                .value(text::count(u64::try_from(most.whole_rupiah()).unwrap_or(0)))
                .hint(format!("At most {}: more is not there.", rp(most)))
                .proposal(),
        )
        .next("Review what is taken back")
        .for_owners()
        .note("For example that the provider gave the money back. Only operators see it.")
        .keep("seen", order.taken_back.get().to_string())
        .says("Never more than the customer has free at that moment. What running requests hold stays theirs.")
        .says("The customer gets a mail. Paying the money back is done at the provider, not here.");
    let review = |form: &Fields| {
        let mut wrong = Vec::new();
        let sum = amount(form, "amount", &mut wrong);
        let note = crate::act::note(form, &mut wrong);
        if sum > left {
            wrong.push(Field::new("amount", format!("Only {} of this payment is left.", rp(left))));
        }
        let taken = if sum < free { sum } else { free };
        let review = Review::new(format!("Take {} back from {name}?", rp(sum)), format!("Take back {}", rp(sum)))
            .sum("Taken back", sum)
            .fact("Customer", name.as_str())
            .fact("Payment", crate::act::Show::Code(id.to_string()))
            .change("Balance", balance, balance.minus_or_zero(taken))
            .fact("Note", note)
            .warn_if(sum > free, format!("Only {} is free now, so no more than that is taken.", rp(free)))
            .danger()
            .code("Taking credit away needs one.");
        checked(review, wrong)
    };
    run(&desk, sheet, review, async |form, _| {
        let sum = amount(&form, "amount", &mut Vec::new());
        let seen = Micros::new(form.get("seen").parse().unwrap_or(0));
        let proof = step_up(&desk, &form).await?;
        let once = form.get("_once");
        let order = desk.ops.pay.reverse(id, sum, seen, form.get("note"), &desk.visit, proof, once).await?;
        // The customer may have spent something between the page and the click.
        let taken = Micros::new(order.taken_back.get() - seen.get());
        let said = if taken < sum {
            format!("{} was taken back. More was not free any more.", rp(taken))
        } else {
            format!("{} was taken back from {name}.", rp(taken))
        };
        Ok(Done::to(format!("/money/{id}"), said))
    })
    .await
}

pub(super) async fn clear_alert(desk: Desk, Path(id): Path<String>) -> Answer {
    let id = number(&id)?;
    let (_, file) = read(&desk, id).await?;
    let alert = file.order.alert.clone().ok_or(Fault::NotFound)?;
    let back = (format!("/money/{id}"), id.to_string());
    let sheet = Sheet::new(Section::Money, (&back.0, &back.1), "Clear this alert?", "")
        .fact("Alert", words::text(&alert))
        .made_from(alert.as_str())
        .note("What you did about it.")
        .says("The same cause does not raise it again for this payment.")
        .at_once();
    let review = |_: &_| Ok(Review::new("", "Clear the alert"));
    run(&desk, sheet, review, async |form, _| {
        desk.ops.pay.clear_alert(id, form.get("note"), &desk.visit).await?;
        Ok(Done::to(format!("/money/{id}"), "The alert is cleared."))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drawing_never_has_more_than_a_hundred_tiles() {
        for rupiah in [1, 20_000, 57_000, 100_000, 5_000_000, 10_000_000] {
            assert!(rupiah / tile(rupiah) <= 100, "{rupiah}");
        }
        assert_eq!(tile(60_000), 1_000);
    }
}
