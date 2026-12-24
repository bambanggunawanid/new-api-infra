//! Questions to a provider: a test, its balance, the models it offers to us (PAR-147 to PAR-149).

use axum::extract::Path;
use blance_accounts::catalogue::{ModelChange, NewModel, NewRoute, RouteChange};
use blance_accounts::operators::By;
use blance_accounts::{Field, OpsError};
use blance_common::ModelId;
use blance_money::text;
use blance_relay::presets::{self, ModelPreset};
use blance_relay::{AskError, RemoteModel};
use blance_store::names::{ModelKind, ProviderKeyState};

use super::provider_edit::sheet;
use super::{href_provider, provider};
use crate::act::{Choice, Done, Input, No, Review, checked, run};
use crate::desk::{Answer, Desk};
use crate::fault::Fault;
use crate::fields::Fields;

impl From<AskError> for Fault {
    fn from(error: AskError) -> Self {
        match error {
            AskError::Unknown => Self::NotFound,
            error => Self::Ops(blance_accounts::OpsError::Refused(error.to_string())),
        }
    }
}

/// One small request. The answer of the provider is shown as it came; only operators see it.
pub(super) async fn test(desk: Desk, Path(id): Path<String>) -> Answer {
    if !desk.is_owner() {
        // A key that is refused in the test serves nobody any more.
        return Err(OpsError::OwnerOnly.into());
    }
    let p = provider(&desk, &id)?;
    let form = desk.around.form.clone().unwrap_or_default();
    let (page, name) = (href_provider(p.id), form.get("model").to_owned());
    if name.is_empty() {
        return desk.go_wrong(&page, "Choose a model for the test.");
    }
    let probe = match desk.ops.relay.probe(p.id, &name).await {
        Ok(probe) => probe,
        Err(error) => return desk.go_wrong(&page, error.to_string()),
    };
    // With several keys nobody can say which one was asked, so nothing is written down about them.
    let in_use: Vec<i64> = p.keys.iter().filter(|k| k.state != ProviderKeyState::Off).map(|k| k.id).collect();
    if let [key] = in_use[..] {
        let problem = (!probe.ok).then(|| probe.says.clone());
        if probe.ok || matches!(probe.status, Some(401 | 403)) {
            desk.ops.accounts.provider_key_answered(By::operator(&desk.visit), key, problem).await?;
        }
    }
    let took = text::no_break(&text::seconds(i64::try_from(probe.took.as_millis()).unwrap_or(i64::MAX)));
    if probe.ok {
        return desk.go(&page, format!("{} answered for {name} in {took}.", p.name));
    }
    let status = probe.status.map_or_else(|| "It was not reached".to_owned(), |status| format!("It answered {status}"));
    desk.go_wrong(&page, format!("The test failed after {took}. {status}: {}", probe.says))
}

/// The one place where dollars may appear (PAR-149).
pub(super) async fn balance(desk: Desk, Path(id): Path<String>) -> Answer {
    let p = provider(&desk, &id)?;
    let page = href_provider(p.id);
    match desk.ops.relay.remote_balance(p.id).await {
        Ok(left) => {
            let rate = desk.ops.store().settings().helper.usd_rate;
            let dollars: Option<f64> = left.amount.parse().ok().filter(|_| left.currency == "USD" && rate > 0);
            #[expect(clippy::cast_possible_truncation, reason = "an estimate in whole rupiah")]
            let rupiah = dollars.map(|usd| crate::act::rp(blance_money::Micros::rupiah((usd * rate as f64) as i64)));
            let about = rupiah.map(|rupiah| format!(", about {rupiah}")).unwrap_or_default();
            desk.go(&page, format!("{} {}{about} is left at {}.", left.currency, left.amount, p.name))
        }
        Err(error) => desk.go_wrong(&page, error.to_string()),
    }
}

/// What can be done with a model of the provider's list.
enum Fit<'a> {
    /// It is served already.
    Served,
    /// We have a model with this id: only the way is missing.
    Known(ModelId),
    /// A preset knows its limits.
    Preset(&'a ModelPreset),
    Unknown,
}

fn fit(desk: &Desk, provider: blance_common::ProviderId, id: &str) -> Fit<'static> {
    let catalogue = desk.ops.store().catalogue();
    let has =
        |m: &blance_store::catalogue::Model| m.routes.iter().any(|r| r.provider == provider && r.upstream_model == id);
    if catalogue.models.iter().any(has) {
        return Fit::Served;
    }
    match (catalogue.model(id), presets::models().iter().find(|m| m.slug == id)) {
        (Some(model), _) => Fit::Known(model.id),
        (None, Some(preset)) => Fit::Preset(preset),
        _ => Fit::Unknown,
    }
}

/// A model with the limits and features of its preset. Its price is set apart, because that is a decision.
pub(super) fn from_preset(preset: &ModelPreset) -> NewModel {
    NewModel {
        slug: preset.slug.clone(),
        kind: ModelKind::parse(&preset.kind).unwrap_or(ModelKind::Chat),
        facts: ModelChange {
            name: preset.name.clone(),
            maker: preset.maker.clone(),
            description: preset.description.clone(),
            context_tokens: preset.context_tokens,
            max_output: preset.max_output,
            default_output: preset.default_output,
            tool_overhead: preset.tool_overhead,
            image_tokens: preset.image_tokens,
            features: preset.features.clone(),
            ..ModelChange::default()
        },
    }
}

fn choice(desk: &Desk, provider: blance_common::ProviderId, model: &RemoteModel) -> Choice {
    let mut notes = Vec::new();
    match fit(desk, provider, &model.id) {
        Fit::Served => notes.push("served already".to_owned()),
        Fit::Known(_) => notes.push("in your list, not yet from here".to_owned()),
        Fit::Preset(_) => notes.push("new, its limits are known".to_owned()),
        Fit::Unknown => notes.push("new, you fill in its limits".to_owned()),
    }
    if let Some(tokens) = model.context_tokens {
        notes.push(format!("{} tokens", text::count(tokens)));
    }
    Choice::new(&model.id, &model.id).note(notes.join(", "))
}

/// Their list, to tick what is served from here. Models that are gone from it are named (PAR-148).
pub(super) async fn offers(desk: Desk, Path(id): Path<String>) -> Answer {
    if !desk.is_owner() {
        // Before the provider is asked for its list.
        return Err(OpsError::OwnerOnly.into());
    }
    let p = provider(&desk, &id)?;
    let mut offered = desk.ops.relay.remote_models(p.id).await.map_err(Fault::from)?;
    offered.sort_by(|a, b| a.id.cmp(&b.id));
    offered.truncate(500);
    let catalogue = desk.ops.store().catalogue();
    let served: Vec<String> = catalogue
        .models
        .iter()
        .flat_map(|m| m.routes.iter().filter(|r| r.provider == p.id).map(|r| r.upstream_model.clone()))
        .collect();
    let gone: Vec<&str> =
        served.iter().filter(|name| !offered.iter().any(|m| m.id == **name)).map(String::as_str).collect();
    let options: Vec<Choice> =
        offered.iter().filter(|m| !served.contains(&m.id)).map(|m| choice(&desk, p.id, m)).collect();
    let rest = format!(
        "{} on their list, {} served from here.",
        text::count(offered.len() as u64),
        text::count(served.len() as u64)
    );
    let mut sheet = sheet(&p, format!("Models that {} offers", p.name), &rest)
        .ask(Input::ticks("models", "Serve these too", options))
        .made_from(served.join("\n"))
        .next("Review the models")
        .for_owners()
        .says("New models are added switched off. Each needs a price before customers can use it.")
        .says("To stop serving one, open the model and remove this provider from it.");
    if !gone.is_empty() {
        sheet = sheet.fact("Not on their list any more", gone.join(", "));
    }
    let review = |form: &Fields| {
        let chosen = form.all("models");
        let mut wrong = Vec::new();
        if chosen.is_empty() {
            wrong.push(Field::new("models", "Tick at least one model."));
        }
        let of = |is: fn(&Fit<'_>) -> bool| -> Vec<&str> {
            chosen.iter().copied().filter(|id| is(&fit(&desk, p.id, id))).collect()
        };
        let known = of(|f| matches!(f, Fit::Known(_)));
        let new = of(|f| matches!(f, Fit::Preset(_)));
        let unknown = of(|f| matches!(f, Fit::Unknown));
        let or = |list: Vec<&str>| if list.is_empty() { "none".to_owned() } else { list.join(", ") };
        let review = Review::new(
            format!("Serve {} from {}?", text::plural(chosen.len() as u64, "more model", "more models"), p.name),
            "Add these models",
        )
        .fact("In your list already", or(known))
        .fact("New, with known limits", or(new))
        .fact("New, limits still to fill in", or(unknown))
        .says(
            "Limits that are not known start low: 8.192 tokens in and 1.024 out. Change them on the page of the model.",
        );
        checked(review, wrong)
    };
    run(&desk, sheet, review, async |form, _| {
        // No code is asked here. One that came along would be used up by the first of several changes.
        let by = By::operator(&desk.visit);
        let chosen = form.all("models");
        let mut added = 0u64;
        for id in &chosen {
            let model = match fit(&desk, p.id, id) {
                Fit::Served => continue,
                Fit::Known(model) => model,
                Fit::Preset(preset) => desk.ops.accounts.add_model(by.clone(), from_preset(preset)).await?,
                Fit::Unknown => {
                    let remote = offered.iter().find(|m| m.id == *id).ok_or_else(|| {
                        No::Fields(vec![Field::new("models", format!("{id} is not on their list any more."))])
                    })?;
                    desk.ops.accounts.add_model(by.clone(), from_list(remote, &p.name)).await?
                }
            };
            let rules = RouteChange { upstream_model: (*id).to_owned(), ..RouteChange::default() };
            desk.ops.accounts.add_route(by.clone(), NewRoute { model, provider: p.id, rules }).await?;
            added += 1;
        }
        let words = text::plural(added, "model is", "models are");
        Ok(Done::to(href_provider(p.id), format!("{words} served from {} too. New ones need a price.", p.name)))
    })
    .await
}

/// A model of which nothing is known but what the list says. Low limits cost nobody more than they expect.
fn from_list(model: &RemoteModel, maker: &str) -> NewModel {
    let context_tokens = model.context_tokens.unwrap_or(8_192);
    let max_output = model.max_output.unwrap_or(1_024).min(context_tokens);
    NewModel {
        slug: model.id.clone(),
        kind: ModelKind::Chat,
        facts: ModelChange {
            name: model.name.clone().unwrap_or_else(|| model.id.clone()).chars().take(80).collect(),
            maker: maker.to_owned(),
            context_tokens,
            max_output,
            default_output: max_output.min(8_192),
            retires_at: model.retires_at,
            ..ModelChange::default()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_without_facts_starts_with_low_limits() {
        let remote = RemoteModel {
            id: "m".to_owned(),
            name: None,
            context_tokens: Some(512),
            max_output: None,
            retires_at: None,
        };
        let new = from_list(&remote, "Maker");
        assert_eq!((new.facts.context_tokens, new.facts.max_output, new.facts.default_output), (512, 512, 512));
        assert_eq!(new.facts.name, "m");
    }

    #[test]
    fn every_preset_makes_a_model_that_fits_together() {
        for preset in presets::models() {
            let new = from_preset(preset);
            let f = &new.facts;
            assert!(f.default_output <= f.max_output && f.max_output <= f.context_tokens, "{}", new.slug);
        }
    }
}
