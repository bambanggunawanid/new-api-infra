//! Which provider answers for a model, under which name there, and in which order (PAR-146, PAR-154).

use axum::extract::Path;
use blance_accounts::Field;
use blance_accounts::catalogue::{NewRoute, RouteChange};
use blance_common::{Ms, ProviderId};
use blance_store::catalogue::{Model, Route};
use blance_store::names::ProviderState;

use super::model_edit::sheet;
use super::{href_model, model};
use crate::act::{Choice, Done, Input, Review, Sheet, Show, checked, number, run};
use crate::desk::{Answer, Desk};
use crate::fault::Fault;
use crate::fields::Fields;

fn ask(sheet: Sheet, now: &RouteChange, slug: &str) -> Sheet {
    sheet
        .ask(
            Input::text("upstream_model", "Its name there")
                .value(&now.upstream_model)
                .optional()
                .hint(format!("Empty: {slug}, as here.")),
        )
        .ask(Input::number("priority", "Priority").value(now.priority.to_string()).hint("The lowest number is asked first. Others wait until it cannot answer."))
        .ask(Input::number("weight", "Weight").value(now.weight.to_string()).hint("Between routes of the same priority: this share of the customers. Each customer stays with one, so that prompt caches work."))
        .ask(Input::check("enabled", "Use this way").value(if now.enabled { "yes" } else { "" }))
        .wide()
}

fn read(form: &Fields, cost: Option<blance_money::Price>, wrong: &mut Vec<Field>) -> RouteChange {
    RouteChange {
        upstream_model: form.get("upstream_model").to_owned(),
        priority: number(form, "priority", wrong).unwrap_or(1),
        weight: number(form, "weight", wrong).unwrap_or(1),
        enabled: form.is("enabled"),
        cost,
    }
}

fn change_of(route: &Route) -> RouteChange {
    RouteChange {
        upstream_model: route.upstream_model.clone(),
        priority: route.priority,
        weight: route.weight,
        enabled: route.enabled,
        cost: route.cost,
    }
}

pub(super) async fn add(desk: Desk, Path(slug): Path<String>) -> Answer {
    let m = model(&desk, &slug)?;
    let catalogue = desk.ops.store().catalogue();
    let options: Vec<Choice> = catalogue
        .providers
        .iter()
        .filter(|p| p.state != ProviderState::Deleted)
        .map(|p| Choice::new(p.id.0.to_string(), &p.name))
        .collect();
    let first = options.first().map(|o| o.value.clone()).unwrap_or_default();
    let sheet = sheet(&m, format!("Who answers for {}?", m.slug), "")
        .ask(Input::select("provider", "Provider", options).value(first));
    let sheet = ask(sheet, &RouteChange::default(), &m.slug).next("Review this way").for_owners();
    let provider = |form: &Fields| form.get("provider").parse().ok().and_then(|id| catalogue.provider(ProviderId(id)));
    let review = |form: &Fields| {
        let mut wrong = Vec::new();
        let new = read(form, None, &mut wrong);
        let Some(p) = provider(form) else {
            wrong.push(Field::new("provider", "Choose a provider. Add one first when the list is empty."));
            return Err(wrong);
        };
        let there = if new.upstream_model.is_empty() { m.slug.clone() } else { new.upstream_model.clone() };
        let review = Review::new(format!("Let {} answer for {}?", p.name, m.slug), "Add this way")
            .fact("Provider", p.name.as_str())
            .fact("Its name there", Show::Code(there))
            .fact("Priority and weight", format!("{}, {}", new.priority, new.weight))
            .fact("Used", if new.enabled { "yes" } else { "not yet" })
            .warn_if(p.state != ProviderState::On, format!("{} is off, so it answers nobody yet.", p.name));
        checked(review, wrong)
    };
    run(&desk, sheet, review, async |form, by| {
        let provider = ProviderId(form.get("provider").parse().unwrap_or(0));
        let new = NewRoute { model: m.id, provider, rules: read(&form, None, &mut Vec::new()) };
        desk.ops.accounts.add_route(by, new).await?;
        Ok(Done::to(href_model(&m.slug), "The way is added. It counts from the next request on."))
    })
    .await
}

fn find(m: &Model, id: i64) -> Result<&Route, Fault> {
    m.routes.iter().find(|r| r.id == id).ok_or(Fault::NotFound)
}

pub(super) async fn edit(desk: Desk, Path((slug, id)): Path<(String, i64)>) -> Answer {
    let m = model(&desk, &slug)?;
    let route = find(&m, id)?;
    let catalogue = desk.ops.store().catalogue();
    let name = catalogue.provider(route.provider).map_or("a provider", |p| p.name.as_str());
    let now = change_of(route);
    // A change of a way counts as one of its model.
    let version = desk.ops.accounts.model_version(m.id).await?;
    let sheet = ask(sheet(&m, format!("{name} for {}", m.slug), ""), &now, &m.slug)
        .keep("version", version.get().to_string())
        .next("Review the change")
        .for_owners();
    let word = |on: bool| if on { "yes" } else { "no" };
    let review = |form: &Fields| {
        let mut wrong = Vec::new();
        let new = read(form, now.cost, &mut wrong);
        let there = if new.upstream_model.is_empty() { m.slug.clone() } else { new.upstream_model.clone() };
        let review = Review::new(format!("Change how {name} answers for {}?", m.slug), "Save the way")
            .change("Its name there", Show::Code(now.upstream_model.clone()), Show::Code(there))
            .change("Priority", now.priority.to_string(), new.priority.to_string())
            .change("Weight", now.weight.to_string(), new.weight.to_string())
            .change("Used", word(now.enabled), word(new.enabled));
        checked(review, wrong)
    };
    run(&desk, sheet, review, async |form, by| {
        let version = Ms::new(form.get("version").parse().unwrap_or(0));
        desk.ops.accounts.change_route(by, id, version, read(&form, now.cost, &mut Vec::new())).await?;
        Ok(Done::to(href_model(&m.slug), "The way is changed."))
    })
    .await
}

pub(super) async fn remove(desk: Desk, Path((slug, id)): Path<(String, i64)>) -> Answer {
    let m = model(&desk, &slug)?;
    let route = find(&m, id)?;
    let catalogue = desk.ops.store().catalogue();
    let name = catalogue.provider(route.provider).map_or("a provider", |p| p.name.as_str());
    let others = m.routes.iter().filter(|r| r.id != id && r.enabled).count();
    let sheet = sheet(&m, format!("Remove {name} from {}?", m.slug), "").for_owners().at_once();
    let review = |_: &_| {
        Ok(Review::new("", "Remove this way")
            .fact("Its name there", Show::Code(route.upstream_model.clone()))
            .fact("Other ways in use", others.to_string())
            .danger())
    };
    run(&desk, sheet, review, async |_, by| {
        desk.ops.accounts.remove_route(by, id).await?;
        Ok(Done::to(href_model(&m.slug), format!("{name} does not answer for {} any more.", m.slug)))
    })
    .await
}
