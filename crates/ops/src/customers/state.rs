//! Hold, closing, erasure (PAR-137, PAR-140, 30-accounts.md 11).

use axum::extract::Path;
use blance_accounts::{AccountState, Field};
use blance_views::Who;

use super::credit::exact;
use super::{find, href, link, may_lift, sheet, so_far};
use crate::act::{Choice, Done, Input, Review, checked, note, rp, run};
use crate::desk::{Answer, Desk};
use crate::fields::Fields;
use crate::words;

const CODE: &str = "Opening and closing accounts needs one.";

pub(super) async fn freeze(desk: Desk, Path(id): Path<String>) -> Answer {
    let page = find(&desk, &id).await?;
    let who = &page.who;
    let sheet = sheet(who, format!("Put {} on hold", who.name), "The balance stays.")
        .ask(Input::area("reason", "What the customer reads").hint("One or two sentences for the mail and the sign-in page."))
        .note("Only operators see it.")
        .next("Review the hold")
        .says("At once they are signed out, no key works, and running requests stop. Payments that arrive are still added.")
        .says("To stop only one key, open their keys. To stop them at one provider, set a stop.");
    let review = |form: &Fields| {
        let mut wrong = Vec::new();
        let note = note(form, &mut wrong);
        if form.get("reason").chars().count() < 3 {
            wrong.push(Field::new("reason", "Write 3 to 500 characters. The customer reads this."));
        }
        let running = page.balance.running_requests;
        let review = Review::new(format!("Put {} on hold?", who.name), format!("Put {} on hold", who.name))
            .fact("Customer", link(who))
            .change("State", "Active", "On hold")
            .fact("Balance", format!("{}, stays", rp(page.balance.balance_idr_micro)))
            .fact("Running requests", if running == 0 { "none".to_owned() } else { format!("{running}, they stop") })
            .fact("The customer reads", form.get("reason"))
            .fact("Note", note)
            .danger()
            .code(CODE);
        checked(review, wrong)
    };
    run(&desk, sheet, review, async |form, by| {
        let (reason, note) = (form.get("reason").to_owned(), form.get("note").to_owned());
        desk.ops.accounts.freeze_customer(by, who.id, reason, note).await?;
        Ok(Done::to(href(who.id), format!("{} is on hold. No key works any more.", who.name)))
    })
    .await
}

pub(super) async fn unfreeze(desk: Desk, Path(id): Path<String>) -> Answer {
    let page = find(&desk, &id).await?;
    let who = &page.who;
    may_lift(&desk, "customer.frozen", "customer", who.id.to_string()).await?;
    let sheet = sheet(who, format!("End the hold of {}?", who.name), "")
        .note("Why they may go on.")
        .says("Their keys work again as they were. Keys that you stopped one by one stay stopped.")
        .at_once();
    let review = |_: &_| Ok(Review::new("", "End the hold").change("State", "On hold", "Active").code(CODE));
    run(&desk, sheet, review, async |form, by| {
        desk.ops.accounts.unfreeze_customer(by, who.id, form.get("note").to_owned()).await?;
        Ok(Done::to(href(who.id), format!("The hold of {} has ended.", who.name)))
    })
    .await
}

fn credit_answer(has_credit: bool) -> Option<Input> {
    let options = vec![
        Choice::new("no", "Not yet").note("The account is not erased while credit is left. You decide later."),
        Choice::new("yes", "Yes, they give it up").note("They said so. It ends with the erasure."),
    ];
    has_credit
        .then(|| Input::choices("gives_up", "Does the customer give up the credit that is left?", options).value("no"))
}

pub(super) async fn close(desk: Desk, Path(id): Path<String>) -> Answer {
    let page = find(&desk, &id).await?;
    let (who, balance) = (&page.who, page.balance.balance_idr_micro);
    let mut sheet = sheet(who, format!("Close the account of {}", who.name), "Erased after 7 days.");
    if let Some(input) = credit_answer(balance.is_positive()) {
        sheet = sheet.ask(input);
    }
    let sheet = sheet
        .while_untouched(who.id, so_far(&desk, who).await?)
        .note("How the customer asked for it, and how you know that it was them.")
        .next("Review the closing")
        .for_owners()
        .says("At once they are signed out, and all keys and programs stop. For 7 days it can be opened again, by you or by signing in.")
        .says("Then name, address and everything personal is erased. Payments and the ledger stay for 10 years without the name.");
    let review = |form: &Fields| {
        let mut wrong = Vec::new();
        let note = note(form, &mut wrong);
        let gives_up = form.get("gives_up") == "yes";
        let credit = match (balance.is_positive(), gives_up) {
            (false, _) => "none left".to_owned(),
            (true, true) => format!("{}, given up", rp(balance)),
            (true, false) => format!("{}, kept until you decide", rp(balance)),
        };
        let review = Review::new(format!("Close the account of {}?", who.name), "Close the account")
            .fact("Customer", link(who))
            .change("State", words::account(page.state).1, "Closing")
            .fact("Credit", credit)
            .fact("Note", note)
            .keep("exact", balance.get().to_string())
            .danger()
            .code(CODE);
        checked(review, wrong)
    };
    run(&desk, sheet, review, async |form, by| {
        // An account without credit has nothing to give up, so nothing may hold up its erasure. What came in since the
        // review was given up by nobody.
        let known = exact(&form);
        let gives_up = (form.get("gives_up") == "yes" || !known.is_positive()).then_some(known);
        desk.ops.accounts.close_customer(by, who.id, gives_up, form.get("note").to_owned()).await?;
        Ok(Done::to(href(who.id), format!("The account of {} is closed. It is erased in 7 days.", who.name)))
    })
    .await
}

pub(super) async fn reopen(desk: Desk, Path(id): Path<String>) -> Answer {
    let page = find(&desk, &id).await?;
    let who = &page.who;
    let sheet = sheet(who, format!("Open the account of {} again?", who.name), "")
        .note("Why it stays.")
        .for_owners()
        .says("Nothing is erased, and the keys work again as they were. Programs and the Telegram bot have to be connected again.")
        .at_once();
    let review = |_: &_| Ok(Review::new("", "Open the account").change("State", "Closing", "Open").code(CODE));
    run(&desk, sheet, review, async |form, by| {
        let state = desk.ops.accounts.reopen_customer(by, who.id, form.get("note").to_owned()).await?;
        let said = match state {
            AccountState::Frozen => format!("{} stays, and is still on hold as before.", who.name),
            _ => format!("The account of {} is open again.", who.name),
        };
        Ok(Done::to(href(who.id), said))
    })
    .await
}

/// Erasing is closing with everything decided: nothing is left that somebody would have to be asked about.
pub(super) async fn erase(desk: Desk, Path(id): Path<String>) -> Answer {
    let page = find(&desk, &id).await?;
    let (who, balance) = (&page.who, page.balance.balance_idr_micro);
    let is_closing = page.state == AccountState::Closing;
    let rest = if is_closing { "The 7 days since the closing count." } else { "It happens in 7 days." };
    let sheet = sheet(who, format!("Erase {}", who.name), rest)
        .while_untouched(who.id, so_far(&desk, who).await?)
        .note("For a privacy request: when it came, and how you know that it was them.")
        .next("Review the erasure")
        .for_owners()
        .says("Erased: name, addresses, sessions, programs, Telegram, messages, and the notes about them. Payments, ledger and log stay under an id without a name; the law asks for 10 years.")
        .says("Copies in backups go within 30 days.");
    let typed = |who: &Who| {
        Input::text("typed", &format!("Type {} to confirm", who.name))
            .hint("The user name, exactly as it stands above.")
    };
    let review = |form: &Fields| {
        let mut wrong = Vec::new();
        let note = note(form, &mut wrong);
        let review = Review::new(format!("Erase {} for good?", who.name), format!("Erase {}", who.name))
            .fact("Customer", link(who))
            .change("State", words::account(page.state).1, "Erased")
            .fact(
                "Credit",
                if balance.is_positive() { format!("{}, given up", rp(balance)) } else { "none left".to_owned() },
            )
            .fact("Note", note)
            .warn_if(
                balance.is_positive(),
                format!("{} of credit ends with the account. Go on only when the customer has said so.", rp(balance)),
            )
            .keep("exact", balance.get().to_string())
            .ask(typed(who))
            .danger()
            .code(CODE);
        checked(review, wrong)
    };
    run(&desk, sheet, review, async |form, by| {
        if form.get("typed") != who.name {
            let says = "This is not the user name.";
            return Err(crate::act::No::Fields(vec![Field::new("typed", says)]));
        }
        desk.ops.accounts.close_customer(by, who.id, Some(exact(&form)), form.get("note").to_owned()).await?;
        Ok(Done::to(href(who.id), format!("{} will be erased. Until then the account can be opened again.", who.name)))
    })
    .await
}

pub(super) async fn bar(desk: Desk, Path(id): Path<String>) -> Answer {
    let page = find(&desk, &id).await?;
    let who = &page.who;
    let sheet = sheet(who, "Keep this address from coming back?", "For three years.")
        .fact("Customer", link(who))
        .while_untouched(who.id, so_far(&desk, who).await?)
        .for_owners()
        .note("What happened, for example that a model’s maker has banned them.")
        .says("Only a hash of the address is kept. Nobody can make an account with it, and the privacy policy says so. The account itself is not closed by this.")
        .at_once();
    let review = |_: &_| Ok(Review::new("", "Keep the address away").danger().code("Barring somebody needs one."));
    run(&desk, sheet, review, async |form, by| {
        desk.ops.accounts.bar_customer(by, who.id, form.get("note").to_owned()).await?;
        Ok(Done::to(href(who.id), "Nobody can make a new account with this address for three years."))
    })
    .await
}
