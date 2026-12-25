//! Adding a model from a preset, its limits, and whether it is served.

use axum::extract::Path;
use blance_accounts::catalogue::{ModelChange, NewModel};
use blance_accounts::{Field, OpsError};
use blance_common::Ms;
use blance_money::text;
use blance_relay::presets;
use blance_store::catalogue::Model;
use blance_store::names::{ModelKind, ModelState};
use blance_ui::Section;
use serde_json::json;

use super::offers::from_preset;
use super::{href_model, model};
use crate::act::{Choice, Done, Input, Review, Sheet, Show, checked, number, run};
use crate::desk::{Answer, Desk};
use crate::fault::Fault;
use crate::fields::{Fields, address, moment, moment_text};
use crate::words;

const BACK: (&str, &str) = ("/service/models", "Models and prices");

/// The form of an action on this model.
pub(super) fn sheet(m: &Model, head: impl Into<String>, rest: &str) -> Sheet {
    Sheet::new(Section::Service, (&href_model(&m.slug), &m.slug), head, rest)
}

/// The facts of a model as fields.
fn ask(sheet: Sheet, now: &ModelChange) -> Sheet {
    let count = |value: u64| text::count(value);
    let features = presets::features().iter().map(|(word, feature)| Choice {
        chosen: now.features.contains(word),
        ..Choice::new(word, word.replace('_', " ")).note(feature.says.replace('`', ""))
    });
    sheet
        .ask(Input::text("name", "Name").value(&now.name))
        .ask(Input::text("maker", "Who makes it").value(&now.maker))
        .ask(Input::number("context_tokens", "Most tokens in").value(count(now.context_tokens)))
        .ask(Input::number("max_output", "Longest answer, tokens").value(count(now.max_output)))
        .ask(
            Input::number("default_output", "Usual limit of an answer")
                .value(count(now.default_output))
                .hint("For requests that name none."),
        )
        .ask(
            Input::number("tool_overhead", "Tokens for tools")
                .value(count(now.tool_overhead))
                .hint("What the maker adds when tools are sent."),
        )
        .ask(Input::number("image_tokens", "Most tokens of an image").value(count(now.image_tokens)))
        .ask(
            Input::number("min_tokens_per_s", "Slowest speed, tokens a second")
                .value(count(now.min_tokens_per_s))
                .hint("Slower answers count as stuck."),
        )
        .ask(Input::number("sort", "Place in the list").value(now.sort.to_string()).hint("Small numbers come first."))
        .ask(
            Input::when("retires_at", "Switched off by its maker")
                .value(moment_text(now.retires_at))
                .hint("Customers see the date."),
        )
        .ask(Input::area("description", "One sentence about it").value(&now.description).optional())
        .ask(Input::ticks("features", "What it can do", features.collect()))
        .wide()
}

fn read(form: &Fields, wrong: &mut Vec<Field>) -> ModelChange {
    let mut count = |name: &'static str| number::<u64>(form, name, wrong).unwrap_or(0);
    let change = ModelChange {
        name: form.get("name").to_owned(),
        maker: form.get("maker").to_owned(),
        description: form.get("description").to_owned(),
        context_tokens: count("context_tokens"),
        max_output: count("max_output"),
        default_output: count("default_output"),
        tool_overhead: count("tool_overhead"),
        image_tokens: count("image_tokens"),
        min_tokens_per_s: count("min_tokens_per_s"),
        features: form.all("features").into_iter().map(str::to_owned).collect(),
        retires_at: None,
        sort: number::<i64>(form, "sort", wrong).unwrap_or(0),
    };
    let retires_at = moment(form.get("retires_at")).unwrap_or_else(|()| {
        wrong.push(Field::new("retires_at", "Choose a day and a time, or leave it empty."));
        None
    });
    ModelChange { retires_at, ..change }
}

fn compare(review: Review, before: &ModelChange, after: &ModelChange) -> Review {
    let count = |value: u64| Show::Text(text::count(value));
    let list = |features: &[String]| {
        let mut features: Vec<String> = features.iter().map(|f| f.replace('_', " ")).collect();
        features.sort_unstable();
        if features.is_empty() { "nothing special".to_owned() } else { features.join(", ") }
    };
    let or = |text: &str| if text.is_empty() { "none".to_owned() } else { text.to_owned() };
    let date = |at: Option<Ms>| at.map_or_else(|| Show::from("no date"), Show::At);
    review
        .change("Name", before.name.as_str(), after.name.as_str())
        .change("Maker", before.maker.as_str(), after.maker.as_str())
        .change("Most tokens in", count(before.context_tokens), count(after.context_tokens))
        .change("Longest answer", count(before.max_output), count(after.max_output))
        .change("Usual limit", count(before.default_output), count(after.default_output))
        .change("Tokens for tools", count(before.tool_overhead), count(after.tool_overhead))
        .change("Most tokens of an image", count(before.image_tokens), count(after.image_tokens))
        .change("Slowest speed, tokens a second", count(before.min_tokens_per_s), count(after.min_tokens_per_s))
        .change("Place in the list", before.sort.to_string(), after.sort.to_string())
        .change("One sentence about it", or(&before.description), or(&after.description))
        .change("It can do", list(&before.features), list(&after.features))
        .change("Switched off", date(before.retires_at), date(after.retires_at))
}

pub(super) async fn new(desk: Desk) -> Answer {
    if !desk.is_owner() {
        return Err(OpsError::OwnerOnly.into());
    }
    let key = desk.around.form.as_ref().unwrap_or(desk.query()).get("preset").to_owned();
    if key.is_empty() {
        let catalogue = desk.ops.store().catalogue();
        let list = presets::models().iter().filter(|m| catalogue.model(&m.slug).is_none()).map(|m| {
            json!({
                "href": address("/service/models/new", &[("preset", &m.slug)]), "name": m.name, "remark": m.remark,
                "note": format!("{}, {} tokens in, {} out", m.maker, text::count(m.context_tokens), text::count(m.max_output)),
            })
        });
        let data = json!({
            "back": BACK, "head": "Add a model.", "rest": "Which one?", "rows": list.collect::<Vec<_>>(),
            "own_href": "/service/models/new?preset=custom", "own": "Another one", "own_note": "You fill in its limits yourself.",
        });
        return desk.page(Section::Service, "Add a model", "ops/service/presets.html", data).await;
    }
    let preset = presets::models().iter().find(|m| m.slug == key);
    if preset.is_none() && key != "custom" {
        return Err(Fault::NotFound);
    }
    let start = preset.map(from_preset);
    let kind = start.as_ref().map_or(ModelKind::Chat, |s| s.kind);
    let kinds = vec![Choice::new("chat", "Answers in words"), Choice::new("embedding", "Embeddings")];
    let sheet = Sheet::new(
        Section::Service,
        BACK,
        "Add a model",
        preset.map_or("You fill in its limits.", |p| p.name.as_str()),
    )
    .keep("preset", key.as_str())
    .ask(
        Input::text("slug", "Model ID")
            .value(preset.map_or("", |p| p.slug.as_str()))
            .hint("The name customers send. It can never be changed."),
    )
    .ask(Input::choices("kind", "What does it do?", kinds).value(kind.as_str()));
    let facts = start.map_or_else(ModelChange::default, |s| s.facts);
    let mut sheet = ask(sheet, &facts)
        .next("Review the model")
        .for_owners()
        .says("It is added switched off. Its page then asks for a price and for a provider.")
        .says("Limits that are too high cost money: the longest answer decides how much credit is held.");
    if let Some(preset) = preset {
        sheet = sheet.says(format!("Limits and features were read on {}.", words::day(&preset.read_on)));
    }
    let review = |form: &Fields| {
        let mut wrong = Vec::new();
        let change = read(form, &mut wrong);
        if form.get("slug").is_empty() {
            wrong.push(Field::new("slug", "Write the ID that customers will send."));
        }
        let review = Review::new(format!("Add {}?", form.get("slug")), "Add the model")
            .fact("Model ID", Show::Code(form.get("slug").to_owned()))
            .fact("Name", format!("{} by {}", change.name, change.maker))
            .fact("Most tokens in", text::count(change.context_tokens))
            .fact("Longest answer", text::count(change.max_output))
            .fact("Usual limit", text::count(change.default_output))
            .fact("State", "Off until it has a price and a provider");
        checked(review, wrong)
    };
    run(&desk, sheet, review, async |form, by| {
        let new = NewModel {
            slug: form.get("slug").to_owned(),
            kind: ModelKind::parse(form.get("kind")).unwrap_or(ModelKind::Chat),
            facts: read(&form, &mut Vec::new()),
        };
        let slug = new.slug.clone();
        desk.ops.accounts.add_model(by, new).await?;
        Ok(Done::to(href_model(&slug), format!("{slug} is added. Set its price next.")))
    })
    .await
}

fn facts_of(m: &Model) -> ModelChange {
    ModelChange {
        name: m.name.clone(),
        maker: m.maker.clone(),
        description: m.description.clone(),
        context_tokens: m.context_tokens,
        max_output: m.max_output,
        default_output: m.default_output,
        tool_overhead: m.tool_overhead,
        image_tokens: m.image_tokens,
        min_tokens_per_s: m.min_tokens_per_s,
        features: m.features.clone(),
        retires_at: m.retires_at,
        sort: m.sort,
    }
}

pub(super) async fn edit(desk: Desk, Path(slug): Path<String>) -> Answer {
    let m = model(&desk, &slug)?;
    let version = desk.ops.accounts.model_version(m.id).await?;
    let now = facts_of(&m);
    let sheet = ask(sheet(&m, format!("Change {}", m.slug), ""), &now)
        .keep("version", version.get().to_string())
        .next("Review the changes")
        .for_owners()
        .says("Requests that run keep what they started with.");
    let review = |form: &Fields| {
        let mut wrong = Vec::new();
        let change = read(form, &mut wrong);
        checked(compare(Review::new(format!("Change {}?", m.slug), "Save the changes"), &now, &change), wrong)
    };
    run(&desk, sheet, review, async |form, by| {
        let version = Ms::new(form.get("version").parse().unwrap_or(0));
        desk.ops.accounts.change_model(by, m.id, version, read(&form, &mut Vec::new())).await?;
        Ok(Done::to(href_model(&m.slug), "The changes are saved."))
    })
    .await
}

pub(super) async fn state(desk: Desk, Path(slug): Path<String>) -> Answer {
    let m = model(&desk, &slug)?;
    let own = super::own_stop(&desk, &m).await?;
    let options = [
        (ModelState::On, "Served", "Customers see it and can use it."),
        (ModelState::Hidden, "Served, not listed", "It works for whoever knows its ID."),
        (ModelState::Off, "Off", "Requests for it are refused and cost nothing."),
    ]
    .into_iter()
    // Staff may only stop something, and give back what they have stopped themselves.
    .filter(|(state, ..)| desk.is_owner() || *state == ModelState::Off || own.as_deref() == Some(state.as_str()))
    .map(|(state, name, note)| Choice::new(state.as_str(), name).note(note));
    let sheet = sheet(&m, format!("Who can use {}?", m.slug), "")
        .ask(Input::choices("state", "State", options.collect()).value(m.state.as_str()))
        .next("Review the change")
        .says("Running requests finish. To end those too, set a stop for this model.");
    let review = |form: &Fields| {
        let Some(state) = ModelState::parse(form.get("state")) else {
            return Err(vec![Field::new("state", "Choose one.")]);
        };
        let review = Review::new(format!("Change {}?", m.slug), "Change the state").change(
            "State",
            words::model(m.state).1,
            words::model(state).1,
        );
        Ok(if state == ModelState::Off { review.danger() } else { review })
    };
    run(&desk, sheet, review, async |form, by| {
        let state = ModelState::parse(form.get("state")).unwrap_or(ModelState::Off);
        desk.ops.accounts.switch_model(by, m.id, state).await?;
        let said = match state {
            ModelState::On => "is served now",
            ModelState::Hidden => "is served, but not listed",
            ModelState::Off => "is off",
        };
        Ok(Done::to(href_model(&m.slug), format!("{} {said}.", m.slug)))
    })
    .await
}
