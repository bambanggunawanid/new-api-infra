//! Adding and taking credit by hand (PAR-135).

use axum::extract::Path;
use blance_accounts::{Field, staff_room};
use blance_money::{MAX_AMOUNT, Micros};

use super::{find, href, link, sheet};
use crate::act::{Choice, Done, Input, Review, amount, checked, note, rp, run};
use crate::desk::{Answer, Desk};
use crate::fields::Fields;

/// More than this at once needs a fresh code (accounts.md 7.1).
const WITHOUT_CODE: Micros = Micros::rupiah(1_000_000);

/// The amount of the review, to the millionth.
pub(super) fn exact(form: &Fields) -> Micros {
    Micros::new(form.get("exact").parse().unwrap_or(0))
}

pub(super) async fn add(desk: Desk, Path(id): Path<String>) -> Answer {
    let page = find(&desk, &id).await?;
    let row = desk.visit.operator.row;
    let room = desk.ask(move |c, _| staff_room(c, row)).await?;
    let (who, balance) = (&page.who, page.balance.balance_idr_micro);
    let mut sheet = sheet(who, format!("Add credit to {}", who.name), "")
        .fact("Balance", balance)
        .ask(Input::amount("amount", "How much?"))
        .note("The customer does not see it. It stays in the ledger and in the log.")
        .next("Review the credit")
        .says("This is credit without a payment. A payment that did not arrive by itself is decided on its own page, so that it cannot count twice.");
    if let Some(room) = room {
        sheet = sheet.fact("You can still give today", room);
    }
    let review = |form: &Fields| {
        let mut wrong = Vec::new();
        let sum = amount(form, "amount", &mut wrong);
        let note = note(form, &mut wrong);
        if room.is_some_and(|room| sum > room) {
            wrong.push(Field::new("amount", "You can give at most Rp\u{a0}1.000.000 a day. Ask an owner."));
        }
        let after = balance.saturating_add(sum);
        if after > MAX_AMOUNT {
            wrong.push(Field::new("amount", "The balance would be above Rp\u{a0}1.000.000.000."));
        }
        let review = Review::new(format!("Add {} to {}?", rp(sum), who.name), format!("Add {}", rp(sum)))
            .sum("Credit", sum)
            .fact("Customer", link(who))
            .change("Balance", balance, after)
            .fact("Note", note)
            .code_if(sum > WITHOUT_CODE, "Asked for more than Rp\u{a0}1.000.000 at once.");
        checked(review, wrong)
    };
    run(&desk, sheet, review, async |form, by| {
        let sum = amount(&form, "amount", &mut Vec::new());
        let (note, once) = (form.get("note").to_owned(), form.get("_once").to_owned());
        let given = desk.ops.accounts.add_credit(by, who.id, sum, note, once).await?;
        let said = if given.is_new {
            format!("{} added to {}. The balance is {} now.", rp(sum), who.name, rp(given.balance_after))
        } else {
            "This was added already, a moment ago. Nothing was added twice.".to_owned()
        };
        Ok(Done::to(href(who.id), said))
    })
    .await
}

pub(super) async fn take(desk: Desk, Path(id): Path<String>) -> Answer {
    let page = find(&desk, &id).await?;
    let (who, balance, free) = (&page.who, page.balance.balance_idr_micro, page.balance.free_idr_micro);
    // Whole rupiah on the page, every millionth in the ledger: "all of it" leaves nothing behind.
    let sheet = sheet(who, format!("Take credit from {}", who.name), "")
        .fact("Balance", balance)
        .fact("Free now", free)
        .ask(
            Input::choices(
                "part",
                "How much?",
                vec![Choice::new("some", "An amount"), Choice::new("all", "All that is free").note(rp(free))],
            )
            .value("some"),
        )
        .ask(Input::amount("amount", "Amount").optional().hint("Left out when you take everything."))
        .ask(Input::area("reason", "What the customer reads").hint("One or two sentences for the mail."))
        .note("Only operators see it.")
        .next("Review what is taken")
        .for_owners()
        .says("What running requests hold stays theirs until they end.")
        .says("To take a payment back, open the payment: then its fee and refund stay together.");
    // What came in since the review was not in it, so it stays: exactly the reviewed sum is taken.
    let sum = |form: &Fields, wrong: &mut Vec<Field>| {
        if form.get("part") != "all" {
            return amount(form, "amount", wrong);
        }
        if form.get("go") == "do" { exact(form) } else { free }
    };
    let review = |form: &Fields| {
        let mut wrong = Vec::new();
        let sum = sum(form, &mut wrong);
        let note = note(form, &mut wrong);
        if sum > free && !wrong.iter().any(|f| f.name == "amount") {
            wrong.push(Field::new("amount", format!("Only {} is free now.", rp(free))));
        }
        if form.get("reason").chars().count() < 3 {
            wrong.push(Field::new("reason", "Write 3 to 500 characters. The customer reads this."));
        }
        let review = Review::new(format!("Take {} from {}?", rp(sum), who.name), format!("Take {}", rp(sum)))
            .sum("Taken", sum)
            .fact("Customer", link(who))
            .change("Balance", balance, balance.minus_or_zero(sum))
            .fact("The customer reads", form.get("reason"))
            .fact("Note", note)
            .keep("exact", sum.get().to_string())
            .danger()
            .code("Taking credit away needs one.");
        checked(review, wrong)
    };
    run(&desk, sheet, review, async |form, by| {
        let sum = sum(&form, &mut Vec::new());
        let text = |name: &str| form.get(name).to_owned();
        let taken = desk.ops.accounts.take_credit(by, who.id, sum, text("reason"), text("note"), text("_once")).await?;
        let said = if taken.is_new {
            format!("{} taken from {}. The balance is {} now.", rp(sum), who.name, rp(taken.balance_after))
        } else {
            "This was taken already, a moment ago. Nothing was taken twice.".to_owned()
        };
        Ok(Done::to(href(who.id), said))
    })
    .await
}
