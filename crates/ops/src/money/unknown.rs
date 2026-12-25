//! `/money/unknown`: money at a provider for an order that this database does not know, and the comparison with the
//! providers' lists (40-payments.md 6 and 15).

use blance_accounts::Field;
use blance_money::{Micros, text};
use blance_pay::UnknownPayment;
use blance_ui::Section;
use serde_json::json;

use super::tabs;
use crate::act::{Done, Input, No, Review, Sheet, Show, checked, note, rp, run};
use crate::customers::resolve;
use crate::desk::{Answer, Desk};
use crate::fault::Fault;
use crate::fields::{Fields, address, moment};
use crate::words;

const BACK: (&str, &str) = ("/money/unknown", "Unknown payments");

pub(super) async fn page(desk: Desk) -> Answer {
    let unknown = desk.ops.pay.unknown_payments(&desk.visit).await?;
    let is_waiting = desk.ask(|c, _| blance_pay::is_waiting_for_reconcile(c)).await?;
    let rows: Vec<_> = unknown
        .iter()
        .map(|u| {
            json!({
                "order": u.order, "provider": words::pay_provider(u.provider), "reference": u.reference,
                "amount_idr": u.amount, "word": u.word, "contact": u.contact, "at": u.at, "is_ours": u.is_ours,
                "assign": address("/money/unknown/assign", &[("id", &u.id)]),
                "settle": address("/money/unknown/settle", &[("id", &u.id)]),
            })
        })
        .collect();
    let data = json!({"tabs": tabs(), "rows": rows, "is_waiting": is_waiting});
    desk.page(Section::Money, "Unknown payments", "ops/money/unknown.html", data).await
}

/// The payment that the address or the form names.
async fn find(desk: &Desk) -> Result<UnknownPayment, Fault> {
    let id = desk.around.form.as_ref().unwrap_or(desk.query()).get("id").to_owned();
    let all = desk.ops.pay.unknown_payments(&desk.visit).await?;
    all.into_iter().find(|payment| payment.id == id).ok_or(Fault::NotFound)
}

fn facts(sheet: Sheet, payment: &UnknownPayment) -> Sheet {
    let amount = payment.amount.map_or_else(|| Show::from("not said"), |idr| Micros::rupiah(idr).into());
    let or = |text: &str| Show::Code(if text.is_empty() { "none".to_owned() } else { text.to_owned() });
    sheet
        .keep("id", payment.id.as_str())
        .fact("Amount", amount)
        .fact("Order number", or(&payment.order))
        .fact(words::pay_provider(payment.provider), or(&payment.reference))
        .fact("Paid by", if payment.contact.is_empty() { "not said" } else { payment.contact.as_str() })
        .fact("Reported", payment.at)
}

pub(super) async fn assign(desk: Desk) -> Answer {
    let payment = find(&desk).await?;
    let typed = desk.around.form.as_ref().map(|form| form.get("customer").to_owned()).unwrap_or_default();
    let who = resolve(&desk, &typed).await?;
    let sheet = Sheet::new(Section::Money, BACK, "Give this payment to a customer", "");
    let sheet = facts(sheet, &payment)
        .ask(Input::text("customer", "Whose money is it?").hint("User name, complete e-mail address, or ID."))
        .note("How you know that it is theirs. Only operators see it.")
        .next("Review the payment")
        .says("The provider is asked again first. What it confirms is added under the same order number, so it can never count twice.");
    let amount = payment.amount.map(Micros::rupiah);
    let review = |form: &Fields| {
        let mut wrong = Vec::new();
        let note = note(form, &mut wrong);
        let Some(who) = &who else {
            wrong.push(Field::new("customer", "Nobody has this name, address or ID."));
            return Err(wrong);
        };
        let sum = amount.map_or_else(|| "this payment".to_owned(), rp);
        let review = Review::new(format!("Give {sum} to {}?", who.name), format!("Give it to {}", who.name))
            .fact("Customer", Show::Link(format!("/customers/{}", who.id), who.name.clone()))
            .fact("Order number", Show::Code(payment.order.clone()))
            .fact("Note", note)
            .says("The customer gets a message.");
        checked(if let Some(amount) = amount { review.sum("Credit", amount) } else { review }, wrong)
    };
    run(&desk, sheet, review, async |form, _| {
        let who = who.as_ref().ok_or(Fault::NotFound)?;
        let once = form.get("_once");
        let order = desk.ops.pay.assign_unknown(&payment.id, who.id, form.get("note"), &desk.visit, once).await?;
        Ok(Done::to(format!("/money/{}", order.id), format!("The payment belongs to {} now.", who.name)))
    })
    .await
}

pub(super) async fn settle(desk: Desk) -> Answer {
    let payment = find(&desk).await?;
    let sheet = Sheet::new(Section::Money, BACK, "Take this payment off the list?", "No credit is added.");
    let sheet =
        facts(sheet, &payment).note("Why it is not ours, for example because it belongs to another shop.").at_once();
    let review = |_: &_| Ok(Review::new("", "Take the payment off the list"));
    run(&desk, sheet, review, async |form, _| {
        desk.ops.pay.settle_unknown(&payment.id, form.get("note"), &desk.visit).await?;
        Ok(Done::to(BACK.0, "The payment is off the list. The log keeps it with your note."))
    })
    .await
}

pub(super) async fn compare(desk: Desk) -> Answer {
    let week = desk.now().minus(std::time::Duration::from_secs(7 * 86_400));
    let day = crate::fields::moment_text(Some(week)).chars().take(10).collect::<String>();
    let sheet = Sheet::new(Section::Money, BACK, "Compare with the payment providers", "")
        .ask(Input::date("from", "From this day on").value(day).proposal())
        .says("Every open and late order is asked again, and the providers’ own lists are read. Nothing can count twice, so this may run as often as you like. It can take a minute.")
        .at_once();
    let review = |_: &_| Ok(Review::new("", "Compare the payments"));
    run(&desk, sheet, review, async |form, _| {
        let from = moment(form.get("from")).ok().flatten().filter(|from| *from <= desk.now());
        let from = from.ok_or_else(|| No::Fields(vec![Field::new("from", "Choose a day until today.")]))?;
        let report = desk.ops.pay.compare(from, &desk.visit).await?;
        let mut said = format!(
            "{} with money compared, {} of ours credited or put aside, {} unknown.",
            text::plural(report.listed.into(), "payment", "payments"),
            text::count(report.found.into()),
            text::count(report.unknown.len() as u64),
        );
        for provider in &report.without_list {
            said += &format!(" {} has no list: compare its portal by hand.", words::pay_provider(*provider));
        }
        if !report.problems.is_empty() {
            return Err(No::Says(
                http::StatusCode::UNPROCESSABLE_ENTITY,
                format!("{said} The comparison is not complete: {}", report.problems.join("; ")),
            ));
        }
        Ok(Done::to(BACK.0, said))
    })
    .await
}

/// After a restore new payments wait for the comparison. When a provider's list does not work, a person decides.
pub(super) async fn skip(desk: Desk) -> Answer {
    let is_waiting = desk.ask(|c, _| blance_pay::is_waiting_for_reconcile(c)).await?;
    let sheet = Sheet::new(Section::Money, BACK, "Let new payments begin without the comparison?", "")
        .made_from(if is_waiting { "waiting" } else { "not waiting" })
        .note("How you compared the payments by hand.")
        .for_owners()
        .says("Use this only when a provider’s list does not work. Compare its portal with the page Payments yourself first.")
        .at_once();
    let review = |_: &_| Ok(Review::new("", "Let payments begin").danger());
    run(&desk, sheet, review, async |form, _| {
        desk.ops.pay.stop_waiting_for_reconcile(form.get("note"), &desk.visit).await?;
        Ok(Done::to(BACK.0, "New payments can begin again."))
    })
    .await
}
