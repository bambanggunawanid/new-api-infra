//! What an owner changes about a provider. New ones start switched off; a new address asks for the key again.

use axum::extract::Path;
use blance_accounts::catalogue::{NewProvider, NewProviderKey, ProviderChange};
use blance_accounts::{Field, OpsError};
use blance_common::{Country, Ms, Secret};
use blance_relay::presets;
use blance_store::catalogue::{Countries, Provider};
use blance_store::names::Wire;
use blance_ui::Section;
use serde_json::json;

use super::{countries, href_provider, options, provider};
use crate::act::{Choice, Done, Input, Review, Sheet, Show, checked, note, run};
use crate::desk::{Answer, Desk};
use crate::fault::Fault;
use crate::fields::{Fields, address as address_of};
use crate::words;

const BACK: (&str, &str) = ("/service/providers", "Providers");
const KEY_CODE: &str = "Keys of providers are worth money.";

/// `ID SG, my` or `*`.
fn country_codes(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '*')
        .filter(|c| !c.is_empty())
        .map(str::to_uppercase)
        .collect()
}

fn country_text(countries: &Countries) -> String {
    match countries {
        Countries::Everywhere => "*".to_owned(),
        Countries::Only(list) => list.iter().map(Country::as_str).collect::<Vec<_>>().join(" "),
    }
}

/// The list as it was typed, in the words of the review.
fn country_words(text: &str, wrong: &mut Vec<Field>) -> String {
    let codes = country_codes(text);
    if codes == ["*"] {
        return countries(&Countries::Everywhere);
    }
    let known: Vec<Country> = codes.iter().filter_map(|code| Country::parse(code)).collect();
    if let Some(code) = codes.iter().find(|code| Country::parse(code).is_none()) {
        wrong.push(Field::new("countries", format!("{code} is not a country code such as ID.")));
    }
    countries(&Countries::Only(known))
}

fn rules(sheet: Sheet, list: &str, date: &str) -> Sheet {
    sheet
        .ask(
            Input::area("countries", "Countries it may serve")
                .value(list)
                .optional()
                .hint("Codes such as ID SG MY, from the provider’s own policy. A star means that it has no rule. Empty: nobody is served."),
        )
        .ask(Input::date("policy_date", "Date of that policy").value(date).optional())
}

/// The first part: which maker. Then its form, filled in from the preset.
pub(super) async fn new(desk: Desk) -> Answer {
    if !desk.is_owner() {
        // The choice of a preset is a page of its own, before the form.
        return Err(OpsError::OwnerOnly.into());
    }
    let fields = desk.around.form.as_ref().unwrap_or(desk.query());
    let key = fields.get("preset").to_owned();
    if key.is_empty() {
        let list = presets::providers().iter().map(|p| {
            json!({"href": address_of("/service/providers/new", &[("preset", &p.key)]), "name": p.name, "note": p.base_url, "remark": p.remark})
        });
        let data = json!({
            "back": BACK, "head": "Add a provider.", "rest": "Who makes the models?", "rows": list.collect::<Vec<_>>(),
            "own_href": "/service/providers/new?preset=custom", "own": "Another one",
            "own_note": "Everything that speaks the format of Anthropic or OpenAI.",
        });
        return desk.page(Section::Service, "Add a provider", "ops/service/presets.html", data).await;
    }
    let preset = presets::provider(&key);
    if preset.is_none() && key != "custom" {
        return Err(Fault::NotFound);
    }
    let wires = vec![Choice::new("anthropic", "Anthropic’s"), Choice::new("openai", "OpenAI’s")];
    let mut sheet =
        Sheet::new(Section::Service, BACK, "Add a provider", preset.map_or("Another one.", |p| p.name.as_str()))
            .keep("preset", key.as_str())
            .ask(
                Input::text("name", "Name")
                    .value(preset.map_or("", |p| p.name.as_str()))
                    .hint("Only operators see it."),
            )
            .ask(
                Input::choices("wire", "Which format does it speak?", wires)
                    .value(preset.map_or("", |p| p.wire.as_str())),
            )
            .ask(
                Input::text("base_url", "Address")
                    .value(preset.map_or("", |p| p.base_url.as_str()))
                    .hint("Without /v1 at the end."),
            );
    let (list, date) =
        preset.map_or((String::new(), ""), |p| (p.countries.join(" "), p.policy_date.as_deref().unwrap_or_default()));
    sheet = rules(sheet, &list, date);
    if key == "custom" {
        sheet = options::ask(sheet, &json!({}));
    }
    let sheet = sheet
        .ask(Input::area("remark", "Remark").value(preset.map_or("", |p| p.remark.as_str())).optional())
        .next("Review the provider")
        .for_owners()
        .says("It starts switched off. Its page then says step by step what is missing.")
        .says(
            "The key is asked in the next step. It is stored sealed, sent only to this address, and never shown again.",
        );
    let is_custom = key == "custom";
    let review = |form: &Fields| {
        let mut wrong = Vec::new();
        let list = country_words(form.get("countries"), &mut wrong);
        if is_custom {
            options::read(form, &mut wrong);
        }
        if Wire::parse(form.get("wire")).is_none() {
            wrong.push(Field::new("wire", "Choose the format."));
        }
        if form.get("name").is_empty() {
            wrong.push(Field::new("name", "Give the provider a name of up to 60 characters."));
        }
        let review = Review::new(format!("Add {}?", form.get("name")), "Add the provider")
            .fact("Name", form.get("name"))
            .fact("Format", Wire::parse(form.get("wire")).map_or("", words::wire))
            .fact("Address", Show::Code(form.get("base_url").to_owned()))
            .fact("Countries", list)
            .fact(
                "Policy of",
                if form.get("policy_date").is_empty() { "not given yet" } else { form.get("policy_date") },
            )
            .ask(Input::text("label", "Name of its key").value("main").hint("To tell several keys apart."))
            .ask(Input::secret("key", "Key").hint("Only its last 4 characters are ever shown."))
            .code(KEY_CODE);
        checked(review, wrong)
    };
    run(&desk, sheet, review, async |form, by| {
        let options = if is_custom { options::read(&form, &mut Vec::new()) } else { json!({}) };
        let new = NewProvider {
            name: form.get("name").to_owned(),
            wire: Wire::parse(form.get("wire")).unwrap_or(Wire::OpenAi),
            preset: key.clone(),
            base_url: form.get("base_url").to_owned(),
            countries: country_codes(form.get("countries")),
            policy_date: form.some("policy_date"),
            options,
            remark: form.get("remark").to_owned(),
        };
        let name = new.name.clone();
        let id = desk.ops.accounts.add_provider(by, new, vec![typed_key(&form)]).await?;
        Ok(Done::to(href_provider(id), format!("{name} is added and switched off. Test it next.")))
    })
    .await
}

/// The key as it stands in the form of this one request.
pub(super) fn typed_key(form: &Fields) -> NewProviderKey {
    NewProviderKey { label: form.get("label").to_owned(), secret: Secret::new(form.get("key").to_owned()) }
}

/// The form of a change of this provider, with its version.
pub(super) fn sheet(p: &Provider, head: impl Into<String>, rest: &str) -> Sheet {
    Sheet::new(Section::Service, (&href_provider(p.id), &p.name), head, rest)
}

/// The version of the provider that the form was made from.
fn version(form: &Fields) -> Ms {
    Ms::new(form.get("version").parse().unwrap_or(0))
}

pub(super) async fn edit(desk: Desk, Path(id): Path<String>) -> Answer {
    let p = provider(&desk, &id)?;
    let detail = desk.ops.accounts.provider_detail(p.id).await?;
    let (list, date) = (country_text(&p.countries), detail.policy_date.clone().unwrap_or_default());
    let sheet = sheet(&p, format!("Change {}", p.name), "").ask(Input::text("name", "Name").value(&p.name));
    let sheet = options::ask(rules(sheet, &list, &date), &p.options)
        .ask(Input::area("remark", "Remark").value(&detail.remark).optional())
        .keep("version", detail.updated_at.get().to_string())
        .next("Review the changes")
        .for_owners()
        .wide()
        .says("A country that is missing here gets “not offered in your country”. Copy the list from the provider’s own page, not from memory.");
    let same_countries = |form: &Fields| {
        let sorted = |text: &str| {
            let mut codes = country_codes(text);
            codes.sort_unstable();
            codes.dedup();
            codes
        };
        sorted(form.get("countries")) == sorted(&list)
    };
    let or = |text: &str| if text.is_empty() { "none".to_owned() } else { text.to_owned() };
    let review = |form: &Fields| {
        let mut wrong = Vec::new();
        let after = country_words(form.get("countries"), &mut wrong);
        let new = options::read(form, &mut wrong);
        let is_same = same_countries(form);
        let before = countries(&p.countries);
        let after = if is_same { before.clone() } else { format!("{after}: {}", or(form.get("countries"))) };
        let line = |options: &serde_json::Value| {
            let all = options::shown(options).into_iter().map(|(name, value)| format!("{name}: {value}"));
            or(&all.collect::<Vec<_>>().join("; "))
        };
        let review = Review::new(format!("Change {}?", p.name), "Save the changes")
            .change("Name", p.name.as_str(), form.get("name"))
            .change("Countries", before, after)
            .change("Policy of", or(&date), or(form.get("policy_date")))
            .change("Options", line(&p.options), line(&new))
            .change("Remark", or(&detail.remark), or(form.get("remark")))
            .code_if(!is_same, "More countries can mean customers that the provider forbids.");
        checked(review, wrong)
    };
    run(&desk, sheet, review, async |form, by| {
        let change = ProviderChange {
            name: Some(form.get("name").to_owned()),
            countries: (!same_countries(&form)).then(|| country_codes(form.get("countries"))),
            policy_date: Some(form.get("policy_date").to_owned()),
            options: Some(options::read(&form, &mut Vec::new())),
            remark: Some(form.get("remark").to_owned()),
        };
        desk.ops.accounts.change_provider(by, p.id, version(&form), change).await?;
        Ok(Done::to(href_provider(p.id), "The changes are saved. They hold from the next request on."))
    })
    .await
}

pub(super) async fn address(desk: Desk, Path(id): Path<String>) -> Answer {
    let p = provider(&desk, &id)?;
    let detail = desk.ops.accounts.provider_detail(p.id).await?;
    let sheet = sheet(&p, format!("Move {} to another address", p.name), "")
        .fact("Address now", Show::Code(p.base_url.clone()))
        .ask(Input::text("base_url", "New address"))
        .keep("version", detail.updated_at.get().to_string())
        .next("Review the move")
        .for_owners()
        .says("All its keys are wiped, because a key belongs to the address it was typed for. You type one again in the next step.")
        .says("Another host may be another company: then the provider is switched off, and its approval and the date of its policy go.");
    let review = |form: &Fields| {
        let mut wrong = Vec::new();
        if form.get("base_url").is_empty() {
            wrong.push(Field::new("base_url", "Write a full address, such as https://api.example.com."));
        }
        let review = Review::new(format!("Move {}?", p.name), format!("Move {}", p.name))
            .change("Address", Show::Code(p.base_url.clone()), Show::Code(form.get("base_url").to_owned()))
            .change("Keys", blance_money::text::plural(p.keys.len() as u64, "key", "keys"), "only the one you type now")
            .ask(Input::text("label", "Name of its key").value("main"))
            .ask(Input::secret("key", "Key for the new address"))
            .danger()
            .code(KEY_CODE);
        checked(review, wrong)
    };
    run(&desk, sheet, review, async |form, by| {
        let to = form.get("base_url").to_owned();
        let is_other = desk.ops.accounts.move_provider(by, p.id, version(&form), to, typed_key(&form)).await?;
        let said = if is_other {
            format!("{} has moved to another host. It is off until you check countries and approval.", p.name)
        } else {
            format!("{} has moved. Test it now.", p.name)
        };
        Ok(Done::to(href_provider(p.id), said))
    })
    .await
}

pub(super) async fn approval(desk: Desk, Path(id): Path<String>) -> Answer {
    let p = provider(&desk, &id)?;
    let detail = desk.ops.accounts.provider_detail(p.id).await?;
    let now = detail.approval_ref.clone().unwrap_or_default();
    let sheet = sheet(&p, format!("Where does {} allow resale?", p.name), "")
        .ask(
            Input::text("approval", "Reference")
                .value(&now)
                .optional()
                .hint("For example the number and date of the contract or the mail. Empty: the record is taken back."),
        )
        .note("Who decided it, and what it covers.")
        .keep("version", detail.updated_at.get().to_string())
        .next("Review the approval")
        .for_owners()
        .says("Until this is recorded, only internal accounts are served by this provider.");
    let review = |form: &Fields| {
        let mut wrong = Vec::new();
        let note = note(form, &mut wrong);
        let or = |text: &str| if text.is_empty() { "not recorded".to_owned() } else { text.to_owned() };
        let is_taken = form.get("approval").is_empty();
        let head = if is_taken {
            format!("Take the approval of {} back?", p.name)
        } else {
            format!("Record the approval of {}?", p.name)
        };
        let review = Review::new(head, if is_taken { "Take the approval back" } else { "Record the approval" })
            .change("Approval", or(&now), or(form.get("approval")))
            .fact("Customers", if is_taken { "are not served by it any more" } else { "are served by it" })
            .fact("Note", note)
            .code("This decides whether customers are served.");
        checked(if is_taken { review.danger() } else { review }, wrong)
    };
    run(&desk, sheet, review, async |form, by| {
        let reference = form.some("approval");
        let is_there = reference.is_some();
        desk.ops.accounts.approve_provider(by, p.id, version(&form), reference, form.get("note").to_owned()).await?;
        let said = if is_there {
            "The approval is recorded."
        } else {
            "The approval is taken back. Only internal accounts are served."
        };
        Ok(Done::to(href_provider(p.id), said))
    })
    .await
}

pub(super) async fn on(desk: Desk, Path(id): Path<String>) -> Answer {
    let p = provider(&desk, &id)?;
    let was = words::provider(p.state, true).1;
    if !super::may_start(&desk, &p).await? {
        return Err(OpsError::OwnerOnly.into());
    }
    let sheet = sheet(&p, format!("Switch {} on?", p.name), "")
        .made_from(p.state.as_str())
        .says("When its keys are refused again, it goes off by itself.")
        .at_once();
    let review = |_: &_| {
        Ok(Review::new("", format!("Switch {} on", p.name))
            .change("State", was, "On")
            .fact("Countries", countries(&p.countries))
            .warn_if(
                p.approval_ref.is_none(),
                "No approval for resale is recorded, so only internal accounts are served.",
            ))
    };
    run(&desk, sheet, review, async |_, by| {
        desk.ops.accounts.switch_provider_on(by, p.id).await?;
        Ok(Done::to(href_provider(p.id), format!("{} is on.", p.name)))
    })
    .await
}

pub(super) async fn off(desk: Desk, Path(id): Path<String>) -> Answer {
    let p = provider(&desk, &id)?;
    let catalogue = desk.ops.store().catalogue();
    // Models that nobody else can answer for stop with it.
    let alone: Vec<&str> = catalogue
        .models
        .iter()
        .filter(|m| m.state != blance_store::names::ModelState::Off)
        .filter(|m| m.routes.iter().any(|r| r.provider == p.id && r.enabled))
        .filter(|m| !m.routes.iter().any(|r| r.provider != p.id && r.enabled))
        .map(|m| m.slug.as_str())
        .collect();
    let was = words::provider(p.state, true).1;
    let sheet = sheet(&p, format!("Switch {} off?", p.name), "")
        .made_from(p.state.as_str())
        .note("Why. Every operator can read it.")
        .says("Running requests finish. To end those too, set a stop for this provider.")
        .at_once();
    let review = |_: &_| {
        let warn = format!("Nobody else answers for {}. They are refused until it is on again.", alone.join(", "));
        Ok(Review::new("", format!("Switch {} off", p.name))
            .change("State", was, "Off")
            .warn_if(!alone.is_empty(), warn)
            .danger())
    };
    run(&desk, sheet, review, async |form, by| {
        desk.ops.accounts.switch_provider_off(by, p.id, form.get("note").to_owned()).await?;
        Ok(Done::to(href_provider(p.id), format!("{} is off.", p.name)))
    })
    .await
}

pub(super) async fn delete(desk: Desk, Path(id): Path<String>) -> Answer {
    let p = provider(&desk, &id)?;
    let catalogue = desk.ops.store().catalogue();
    let served = catalogue.models.iter().filter(|m| m.routes.iter().any(|r| r.provider == p.id)).count();
    let count = |n: usize, one, many| blance_money::text::plural(n as u64, one, many);
    let sheet = sheet(&p, format!("Delete {}?", p.name), "")
        .ask(Input::text("typed", &format!("Type {} to confirm", p.name)))
        .for_owners()
        .says("Its keys are wiped, and it serves no model any more. Old requests keep its name.")
        .at_once();
    let review = |_: &_| {
        Ok(Review::new("", format!("Delete {}", p.name))
            .fact("Keys", count(p.keys.len(), "key", "keys"))
            .fact("Models it serves", count(served, "model", "models"))
            .danger()
            .code("Deleting a provider needs one."))
    };
    run(&desk, sheet, review, async |form, by| {
        desk.ops.accounts.delete_provider(by, p.id, form.get("typed").to_owned()).await?;
        Ok(Done::to(BACK.0, format!("{} is deleted.", p.name)))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn countries_are_read_however_they_are_separated() {
        assert_eq!(country_codes(" id, SG;my\nTH "), ["ID", "SG", "MY", "TH"]);
        assert_eq!(country_codes("*"), ["*"]);
        let mut wrong = Vec::new();
        assert_eq!(country_words("ID SG", &mut wrong), "2 countries");
        assert!(wrong.is_empty());
        country_words("ID Indonesia", &mut wrong);
        assert_eq!(wrong[0].name, "countries");
    }
}
