//! `/log/privacy`: requests about personal data with their clock of 72 hours.

use axum::extract::Path;
use blance_accounts::Field;
use blance_accounts::people::PrivacyRequest;
use blance_store::names::{PrivacyKind, PrivacyState};
use blance_ui::Section;
use serde_json::json;

use super::tabs;
use crate::act::{Choice, Done, Input, Review, Sheet, Show, checked, run};
use crate::desk::{Answer, Desk};
use crate::fault::Fault;
use crate::fields::Fields;
use crate::words;

const BACK: (&str, &str) = ("/log/privacy", "Privacy requests");

pub(super) async fn page(desk: Desk) -> Answer {
    let all = desk.ops.accounts.all_privacy_requests(&desk.visit).await?;
    let now = desk.now();
    let open = all.iter().filter(|r| r.state == PrivacyState::Open).count();
    let rows: Vec<_> = all
        .iter()
        .map(|r| {
            json!({
                "row": r.row, "customer": {"id": r.customer, "name": r.username}, "asks": words::privacy(r.kind),
                "received_at": r.received_at, "due_at": r.due_at, "is_open": r.state == PrivacyState::Open,
                "is_late": r.state == PrivacyState::Open && r.due_at <= now, "state": words::privacy_state(r.state),
                "answer": r.answer, "closed_at": r.closed_at,
            })
        })
        .collect();
    let data = json!({
        "tabs": tabs(), "rows": rows, "open": open, "may": desk.is_owner(),
        "owners": if desk.is_owner() { String::new() } else { desk.owners().await? },
    });
    desk.page(Section::Log, "Privacy requests", "ops/log/privacy.html", data).await
}

/// What to do before the answer, with a link to it.
fn first(request: &PrivacyRequest) -> (&'static str, String) {
    let page = format!("/customers/{}", request.customer);
    match request.kind {
        PrivacyKind::Export => ("Download the file first and send it apart from this answer.", page + "/export"),
        PrivacyKind::Erase => ("Erase the account first. It takes 7 days; say so in the answer.", page + "/erase"),
        PrivacyKind::Correct => ("Change the facts first.", page + "/edit"),
        PrivacyKind::Restrict | PrivacyKind::Object => {
            ("Put the account on hold first: then nothing is done with their data.", page + "/freeze")
        }
    }
}

pub(super) async fn answer(desk: Desk, Path(row): Path<i64>) -> Answer {
    let all = desk.ops.accounts.all_privacy_requests(&desk.visit).await?;
    let request = all.into_iter().find(|r| r.row == row && r.state == PrivacyState::Open).ok_or(Fault::NotFound)?;
    let name = request.username.clone();
    let (says, href) = first(&request);
    let customer = Show::Link(format!("/customers/{}", request.customer), name.clone());
    let options = vec![
        Choice::new("done", "It is done"),
        Choice::new("refused", "It is refused").note("Say why, and where they can complain."),
    ];
    let sheet = Sheet::new(Section::Log, BACK, format!("Answer {name}"), "")
        .fact("Customer", customer.clone())
        .fact("They ask for", words::privacy(request.kind))
        .fact("Received", request.received_at)
        .fact("Due", request.due_at)
        .fact("First", Show::Link(href, "Do what they ask".to_owned()))
        .ask(Input::choices("state", "What came of it?", options))
        .next("Review the answer")
        .for_owners()
        .ask(Input::area("answer", "Your answer").hint("They get it by mail, word for word."))
        .says(says);
    let review = |form: &Fields| {
        let mut wrong = Vec::new();
        if !matches!(form.get("state"), "done" | "refused") {
            wrong.push(Field::new("state", "Choose what came of it."));
        }
        if form.get("answer").chars().count() < 3 {
            wrong.push(Field::new("answer", "Write 3 to 4.000 characters. The customer reads this."));
        }
        let state = if form.get("state") == "refused" { "Refused" } else { "Done" };
        let review = Review::new(format!("Send this answer to {name}?"), "Send the answer")
            .fact("Customer", customer.clone())
            .fact("They asked for", words::privacy(request.kind))
            .change("State", "Open", state)
            .fact("Your answer", form.get("answer"));
        checked(review, wrong)
    };
    run(&desk, sheet, review, async |form, by| {
        let state = PrivacyState::parse(form.get("state")).unwrap_or(PrivacyState::Open);
        desk.ops.accounts.answer_privacy(by, row, state, form.get("answer").to_owned()).await?;
        Ok(Done::to(BACK.0, format!("The answer to {name} is on its way.")))
    })
    .await
}
