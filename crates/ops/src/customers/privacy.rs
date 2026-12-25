//! Requests about personal data that came by mail (30-accounts.md 11).

use axum::body::Body;
use axum::extract::Path;
use axum::response::IntoResponse;
use blance_accounts::Field;
use blance_store::names::PrivacyKind;
use http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};

use super::{find, link, sheet, so_far};
use crate::act::{Choice, Done, Input, No, Review, checked, note as note_of, run};
use crate::desk::{Answer, Desk};
use crate::fields::Fields;
use crate::words;

pub(super) async fn note(desk: Desk, Path(id): Path<String>) -> Answer {
    let page = find(&desk, &id).await?;
    let who = &page.who;
    let kinds = PrivacyKind::ALL.iter().map(|kind| Choice::new(kind.as_str(), words::capital(words::privacy(*kind))));
    let sheet = sheet(who, format!("{} asks about their data", who.name), "")
        .ask(Input::choices("kind", "What do they ask for?", kinds.collect()))
        .while_untouched(who.id, so_far(&desk, who).await?)
        .note("When and how it came, and how you know that it was them.")
        .next("Review the request")
        .says("The clock of 72 hours starts now. Until it is answered, Today and the log show how much is left.");
    let review = |form: &Fields| {
        let mut wrong = Vec::new();
        let note = note_of(form, &mut wrong);
        let kind = PrivacyKind::parse(form.get("kind"));
        if kind.is_none() {
            wrong.push(Field::new("kind", "Choose what they ask for."));
        }
        let due = desk.now().plus(std::time::Duration::from_secs(72 * 3_600));
        let review = Review::new("Write this request down?", "Write the request down")
            .fact("Customer", link(who))
            .fact("They ask for", kind.map_or("", words::privacy))
            .fact("Answer due", due)
            .fact("Note", note);
        checked(review, wrong)
    };
    run(&desk, sheet, review, async |form, by| {
        let kind = PrivacyKind::parse(form.get("kind")).unwrap_or(PrivacyKind::Export);
        desk.ops.accounts.note_privacy(by, who.id, kind, form.get("note").to_owned()).await?;
        Ok(Done::to("/log/privacy", format!("The request of {} is written down. It is due in 72 hours.", who.name)))
    })
    .await
}

/// The same file that the customer can make, for the answer to a request. It is built while it is sent.
pub(super) async fn export(desk: Desk, Path(id): Path<String>) -> Answer {
    let page = find(&desk, &id).await?;
    let who = &page.who;
    let sheet = sheet(who, format!("Download the data of {}?", who.name), "")
        .fact("Customer", link(who))
        .note("The request it is for.")
        .for_owners()
        .says("The file holds everything that belongs to them: account, keys without their secret part, usage, payments, sign-ins. Send it only to the address of the account, and delete your copy.")
        .at_once();
    let review = |_: &_| Ok(Review::new("", "Download the data").code("The file holds personal data."));
    run(&desk, sheet, review, async |form, by| {
        let file = desk.ops.accounts.export_for(by, who.id, form.get("note").to_owned()).await.map_err(No::from)?;
        let headers = [
            (CONTENT_TYPE, "application/zip".to_owned()),
            (CONTENT_DISPOSITION, format!("attachment; filename=\"{}.zip\"", who.id)),
        ];
        Ok(Done::Page((headers, Body::from_stream(file)).into_response()))
    })
    .await
}
