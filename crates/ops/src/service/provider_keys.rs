//! Keys of a provider: written once, never read again by anybody (PAR-145).

use axum::extract::Path;
use blance_accounts::operators::By;
use blance_common::ProviderId;
use blance_store::names::ProviderState;

use super::provider_edit::{sheet, typed_key};
use super::{href_provider, provider};
use crate::act::{Done, Input, Review, Show, run};
use crate::desk::{Answer, Desk};
use crate::fault::Fault;

const CODE: &str = "Keys of providers are worth money.";

pub(super) async fn add(desk: Desk, Path(id): Path<String>) -> Answer {
    let p = provider(&desk, &id)?;
    let sheet = sheet(&p, format!("Add a key for {}", p.name), "")
        .fact("It is sent only to", Show::Code(p.base_url.clone()))
        .ask(Input::text("label", "Name of the key").hint("To tell several keys apart, for example the date."))
        .ask(Input::secret("key", "Key").hint("Only its last 4 characters are ever shown."))
        .for_owners()
        .at_once();
    let first = first_model(&desk, p.id);
    // Off after errors: with the new key the whole repair is one form.
    let sheet = if p.state != ProviderState::On && first.is_some() {
        let words = format!("Test it, and switch {} on when it works", p.name);
        sheet.ask(Input::check("on", &words).value("yes").hint("The test is one small request."))
    } else {
        sheet.says("To replace a key, add the new one first, test it, and then remove the old one. So no request fails in between.")
    };
    let review = |_: &_| Ok(Review::new("", "Add the key").code(CODE));
    run(&desk, sheet, review, async |form, by| {
        let accounts = &desk.ops.accounts;
        let key = accounts.add_provider_key(by, p.id, typed_key(&form)).await?;
        let page = href_provider(p.id);
        let Some(model) = first.filter(|_| form.is("on")) else {
            return Ok(Done::to(page, format!("The key is added to {}. Test it now.", p.name)));
        };
        // The code is used up by the key. What follows needs an owner and no code.
        let by = || By::operator(&desk.visit);
        let probe = desk.ops.relay.probe(p.id, &model).await.map_err(Fault::from)?;
        if !probe.ok {
            if matches!(probe.status, Some(401 | 403)) {
                accounts.provider_key_answered(by(), key, Some(probe.says.clone())).await?;
            }
            let says = format!("The key is added, but its test failed: {} {} stays off.", probe.says, p.name);
            return Ok(Done::Wrong(page, says));
        }
        accounts.provider_key_answered(by(), key, None).await?;
        accounts.switch_provider_on(by(), p.id).await?;
        Ok(Done::to(page, format!("The key works, and {} is on.", p.name)))
    })
    .await
}

/// A model that this provider serves, by its name there: the test asks for it.
fn first_model(desk: &Desk, id: ProviderId) -> Option<String> {
    let catalogue = desk.ops.store().catalogue();
    let routes = catalogue.models.iter().flat_map(|m| m.routes.iter());
    routes.filter(|r| r.provider == id && r.enabled).map(|r| r.upstream_model.clone()).next()
}

pub(super) async fn change(desk: Desk, Path((id, key, change)): Path<(String, i64, String)>) -> Answer {
    let p = provider(&desk, &id)?;
    let row = p.keys.iter().find(|k| k.id == key).ok_or(Fault::NotFound)?;
    let name = if row.label.is_empty() { format!("…{}", row.last4) } else { row.label.clone() };
    let (head, button, before, after, is_removal) = match change.as_str() {
        "off" => (format!("Leave the key {name} out?"), "Leave the key out", "In use", "Left out", false),
        "on" => (format!("Use the key {name} again?"), "Use the key", "Left out", "In use", false),
        "remove" => (format!("Remove the key {name}?"), "Remove the key", "Stored", "Wiped", true),
        _ => return Err(Fault::NotFound),
    };
    let sheet = sheet(&p, head, "")
        .fact("Ends in", Show::Code(row.last4.clone()))
        .made_from(row.state.as_str())
        .for_owners()
        .at_once();
    let review = |_: &_| {
        let review = Review::new("", button).change("Key", before, after);
        Ok(if is_removal {
            review.says("End it at the provider too. Here it cannot be brought back.").danger().code(CODE)
        } else {
            review
        })
    };
    run(&desk, sheet, review, async |_, by| {
        let accounts = &desk.ops.accounts;
        let said = match change.as_str() {
            "remove" => {
                accounts.remove_provider_key(by, key).await?;
                "is removed"
            }
            "on" => {
                accounts.switch_provider_key(by, key, true).await?;
                "is used again"
            }
            _ => {
                accounts.switch_provider_key(by, key, false).await?;
                "is left out"
            }
        };
        Ok(Done::to(href_provider(p.id), format!("The key {name} {said}.")))
    })
    .await
}
