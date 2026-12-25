//! Getting in: the link for a first password, and a second factor that was lost (35-security.md 6).

use axum::extract::Path;
use blance_common::Ms;
use blance_ui::Section;
use serde_json::json;

use super::{find, href, link as link_to, sheet, so_far};
use crate::act::{Done, Review, run};
use crate::desk::{Answer, Desk};
use crate::fault::Fault;

/// The page that shows a link once.
pub(super) async fn shown_once(desk: &Desk, back: &str, name: &str, link: &str, until: Ms) -> Result<Done, Fault> {
    let data = json!({
        "back": (back, name), "head": format!("The link for {name}."), "rest": "It is shown only now.", "label": "Link",
        "secret": link, "until": until,
        "says": "With it they choose their password. Send it on a way that only they can read. A newer link replaces it.",
    });
    Ok(Done::Page(desk.page(Section::Customers, "One-time link", "ops/secret.html", data).await?))
}

pub(super) async fn link(desk: Desk, Path(id): Path<String>) -> Answer {
    let page = find(&desk, &id).await?;
    let who = &page.who;
    let sheet = sheet(who, format!("Make a link for the first password of {}?", who.name), "")
        .fact("Customer", link_to(who))
        .while_untouched(who.id, so_far(&desk, who).await?)
        .note("Who asked, and where the link goes.")
        .says("This works only while nobody has ever signed in. Later the customer asks for a reset on the website, and nobody of the house can choose a password for them.")
        .at_once();
    let review = |_: &_| Ok(Review::new("", "Make the link"));
    run(&desk, sheet, review, async |form, by| {
        let made = desk.ops.accounts.new_password_link(by, who.id, form.get("note").to_owned()).await?;
        Ok(shown_once(&desk, &href(who.id), &who.name, made.link.expose(), made.expires_at).await?)
    })
    .await
}

/// Starts the removal, or takes it back while it runs.
pub(super) async fn second_factor(desk: Desk, Path(id): Path<String>) -> Answer {
    let page = find(&desk, &id).await?;
    let who = &page.who;
    if let Some(on) = page.two_steps_end_at {
        let sheet = sheet(who, format!("Keep the second factor of {}?", who.name), "")
            .fact("It would go", on)
            .note("Why it stays.")
            .at_once();
        let review = |_: &_| Ok(Review::new("", "Keep the second factor"));
        return run(&desk, sheet, review, async |form, by| {
            desk.ops.accounts.cancel_totp_removal(by, who.id, form.get("note").to_owned()).await?;
            Ok(Done::to(href(who.id), "The second factor stays."))
        })
        .await;
    }
    let on = desk.now().plus(std::time::Duration::from_secs(72 * 3_600));
    let sheet = sheet(who, format!("Remove the second factor of {}?", who.name), "It takes 72 hours.")
        .fact("Customer", link_to(who))
        .fact("It goes", on)
        .note("How you recognised them.")
        .says("They get a mail now and one after 48 hours. Each has a link that stops the removal: whoever has the mailbox but not the account can do nothing before the real owner has read it.")
        .says("A recovery code would be faster. Ask first whether they have one.")
        .at_once();
    let review = |_: &_| Ok(Review::new("", "Start the removal").danger().code("Removing a second factor needs one."));
    run(&desk, sheet, review, async |form, by| {
        desk.ops.accounts.start_totp_removal(by, who.id, form.get("note").to_owned()).await?;
        Ok(Done::to(
            href(who.id),
            "The removal has started. The second factor goes in 72 hours, unless somebody stops it.",
        ))
    })
    .await
}
