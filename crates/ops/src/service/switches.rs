//! `/service/switches`: emergency stops (accounts.md 15). Setting one is fast and needs only a reason; lifting one needs a
//! fresh code.

use blance_accounts::{Field, OpsError};
use blance_common::{Country, Id, Key, ModelId, ProviderId};
use blance_store::names::{ProviderState, Scope};
use blance_store::switches::{NewSwitch, Target};
use blance_ui::Section;
use blance_views::ops;
use serde_json::json;

use super::stops::{lift as lift_link, setter, who};
use super::tabs;
use crate::act::{Choice, Done, Input, No, Review, Sheet, checked, run};
use crate::customers::resolve;
use crate::desk::{Answer, Desk};
use crate::fault::Fault;
use crate::fields::{Fields, address, moment};
use crate::words;

const BACK: (&str, &str) = ("/service/switches", "Stops");

pub(super) async fn page(desk: Desk) -> Answer {
    let rows = desk.ask(ops::switches).await?;
    let in_force = rows.iter().filter(|row| row.in_force).count();
    let list: Vec<_> = rows
        .iter()
        .map(|s| {
            json!({
                "what": words::scope(s.scope), "name": if s.name.is_empty() { &s.target } else { &s.name },
                "has_name": !matches!(s.scope, Scope::All | Scope::Signup | Scope::DeviceFlow),
                "reason": s.reason, "public": s.public_text, "stop_running": s.stop_running, "by": setter(&desk, &s.set_by),
                "at": s.set_at, "until": s.until, "in_force": s.in_force, "lift": lift_link(&desk, s),
            })
        })
        .collect();
    let scopes = [
        (Scope::All, "Nobody is served, whatever they ask."),
        (Scope::Provider, "All its models, unless somebody else has them."),
        (Scope::Model, "One model, at every provider."),
        (Scope::Customer, "One account, with all its keys. The balance stays."),
        (Scope::Key, "One key. The other keys of the account go on."),
        (Scope::Country, "Requests that come from there."),
        (Scope::CustomerProvider, "After a ban there. Without an end."),
        (Scope::Signup, "Accounts that exist go on as before."),
        (Scope::DeviceFlow, "Programs can still sign in through the browser."),
    ];
    let kinds: Vec<_> = scopes
        .iter()
        .map(|(scope, note)| {
            json!({
                "href": address("/service/switches/new", &[("scope", scope.as_str())]), "name": words::scope(*scope), "note": note,
            })
        })
        .collect();
    let data = json!({
        "tabs": tabs(), "rows": list, "in_force": in_force, "kinds": kinds, "owners": if desk.is_owner() { String::new() } else { desk.owners().await? },
    });
    desk.page(Section::Service, "Stops", "ops/service/switches.html", data).await
}

/// What stands in the field `target`, read for its scope. The customer was looked up before.
fn target(scope: Scope, form: &Fields, customer: Option<Id<blance_common::Usr>>) -> Option<Target> {
    let text = form.get("target");
    Some(match scope {
        Scope::All => Target::All,
        Scope::Signup => Target::Signup,
        Scope::DeviceFlow => Target::DeviceFlow,
        Scope::Provider => Target::Provider(ProviderId(text.parse().ok()?)),
        Scope::Model => Target::Model(ModelId(text.parse().ok()?)),
        Scope::Key => Target::Key(text.parse::<Id<Key>>().ok()?),
        Scope::Country => Target::Country(Country::parse(&text.to_uppercase())?),
        Scope::Customer => Target::Customer(customer?),
        Scope::CustomerProvider => Target::CustomerProvider(customer?, ProviderId(form.get("provider").parse().ok()?)),
    })
}

pub(super) async fn set(desk: Desk) -> Answer {
    let fields = desk.around.form.as_ref().unwrap_or(desk.query()).clone();
    let scope = Scope::parse(fields.get("scope")).ok_or(Fault::NotFound)?;
    let catalogue = desk.ops.store().catalogue();
    let customer = if matches!(scope, Scope::Customer | Scope::CustomerProvider) {
        resolve(&desk, fields.get("target")).await?
    } else {
        None
    };
    let providers = || {
        let list = catalogue.providers.iter().filter(|p| p.state != ProviderState::Deleted);
        list.map(|p| Choice::new(p.id.0.to_string(), &p.name)).collect::<Vec<_>>()
    };
    let models = || catalogue.models.iter().map(|m| Choice::new(m.id.0.to_string(), &m.slug)).collect::<Vec<_>>();
    let mut sheet = Sheet::new(Section::Service, BACK, format!("Stop: {}", words::scope(scope).to_lowercase()), "")
        .keep("scope", scope.as_str());
    sheet = match scope {
        Scope::Provider => sheet.ask(Input::select("target", "Provider", providers())),
        Scope::Model => sheet.ask(Input::select("target", "Model", models())),
        Scope::Key => {
            sheet.ask(Input::text("target", "Key").hint("Its ID begins with key_. The page of the customer has it."))
        }
        Scope::Country => sheet.ask(Input::text("target", "Country").hint("Two letters, such as ID.")),
        Scope::Customer => {
            sheet.ask(Input::text("target", "Customer").hint("User name, complete e-mail address, or ID."))
        }
        Scope::CustomerProvider => sheet
            .ask(Input::text("target", "Customer").hint("User name, complete e-mail address, or ID."))
            .ask(Input::select("provider", "Provider", providers())),
        Scope::All | Scope::Signup | Scope::DeviceFlow => sheet,
    };
    let stops_requests = !matches!(scope, Scope::Signup | Scope::DeviceFlow);
    let mut sheet =
        sheet.ask(Input::area("reason", "Reason").hint("Every operator reads it, and it stays in the log.")).ask(
            Input::area("public_text", "What customers read")
                .optional()
                .hint("Empty: the usual sentence for this case."),
        );
    if stops_requests {
        sheet = sheet.ask(
            Input::check("stop_running", "End running requests too")
                .hint("Within a second. What was delivered is charged."),
        );
    }
    let sheet = sheet
        .ask(Input::when("until", "Ends by itself").hint("Time in Jakarta. Empty: until somebody lifts it."))
        .next("Review the stop")
        .says(
            "It holds from the next request on. No code is asked, because stopping must be fast. Lifting it needs one.",
        );
    let name = |form: &Fields| -> String {
        let of = |list: Vec<Choice>, field: &str| list.into_iter().find(|c| c.value == form.get(field)).map(|c| c.name);
        match scope {
            Scope::Provider => of(providers(), "target").unwrap_or_default(),
            Scope::Model => of(models(), "target").unwrap_or_default(),
            Scope::Customer => customer.as_ref().map(|who| who.name.clone()).unwrap_or_default(),
            Scope::CustomerProvider => format!(
                "{} at {}",
                customer.as_ref().map(|who| who.name.clone()).unwrap_or_default(),
                of(providers(), "provider").unwrap_or_default()
            ),
            Scope::Country => Country::parse(&form.get("target").to_uppercase())
                .map_or("", blance_accounts::countries::name)
                .to_owned(),
            Scope::Key => form.get("target").to_owned(),
            Scope::All | Scope::Signup | Scope::DeviceFlow => words::scope(scope).to_owned(),
        }
    };
    let id = customer.as_ref().map(|who| who.id);
    let now = desk.now();
    let review = |form: &Fields| {
        let mut wrong = Vec::new();
        if target(scope, form, id).is_none() {
            let says = match scope {
                Scope::Customer | Scope::CustomerProvider => "Nobody has this name, address or ID.",
                Scope::Key => "This is not the ID of a key.",
                Scope::Country => "This is not a country code such as ID.",
                _ => "Choose one from the list.",
            };
            wrong.push(Field::new("target", says));
        }
        if form.get("reason").chars().count() < 3 {
            wrong.push(Field::new("reason", "Write the reason, 3 to 500 characters."));
        }
        let until = moment(form.get("until")).unwrap_or_else(|()| {
            wrong.push(Field::new("until", "Choose a day and a time, or leave it empty."));
            None
        });
        let or = |text: &str| if text.is_empty() { "the usual sentence".to_owned() } else { text.to_owned() };
        let mut review = Review::new(
            format!("Stop {}?", name(form)),
            if matches!(scope, Scope::All | Scope::Signup | Scope::DeviceFlow) {
                "Set the stop now".to_owned()
            } else {
                format!("Stop {} now", name(form))
            },
        )
        .fact("What", words::scope(scope))
        .fact("Which", name(form))
        .fact("Reason", form.get("reason"))
        .fact("Customers read", or(form.get("public_text")))
        .fact("Ends", until.map_or_else(|| "when somebody lifts it".into(), crate::act::Show::At))
        .danger();
        if stops_requests {
            review =
                review.fact("Running requests", if form.is("stop_running") { "end within a second" } else { "finish" });
        }
        if let Some(old) = target(scope, form, id).and_then(|target| catalogue.switch(&target, now)) {
            review = review.warn(format!(
                "{} stopped it already: “{}”. This stop takes its place.",
                who(&desk, &old.set_by),
                old.reason
            ));
        }
        checked(review, wrong)
    };
    run(&desk, sheet, review, async |form, by| {
        let target =
            target(scope, &form, id).ok_or_else(|| No::Fields(vec![Field::new("target", "Choose what to stop.")]))?;
        let switch = NewSwitch {
            target,
            reason: form.get("reason").to_owned(),
            public_text: form.some("public_text"),
            stop_running: form.is("stop_running"),
            until: moment(form.get("until")).ok().flatten(),
        };
        desk.ops.accounts.set_switch(by, switch).await?;
        Ok(Done::to(BACK.0, format!("The stop is set: {}.", name(&form))))
    })
    .await
}

pub(super) async fn lift(desk: Desk) -> Answer {
    let fields = desk.around.form.as_ref().unwrap_or(desk.query()).clone();
    let (scope, text) = (fields.get("scope").to_owned(), fields.get("target").to_owned());
    let target = Scope::parse(&scope).and_then(|scope| Target::parse(scope, &text)).ok_or(Fault::NotFound)?;
    let rows = desk.ask(ops::switches).await?;
    let row = rows.iter().find(|row| row.scope == target.scope() && row.target == text).ok_or(Fault::NotFound)?;
    let name = if row.name.is_empty() { words::scope(row.scope).to_owned() } else { row.name.clone() };
    if lift_link(&desk, row).is_none() {
        return Err(OpsError::OwnerOnly.into());
    }
    let sheet = Sheet::new(Section::Service, BACK, format!("Lift the stop: {name}?"), "")
        .fact("What", words::scope(row.scope))
        .fact("Reason", row.reason.as_str())
        .fact("Set by", words::actor(&row.set_by))
        .fact("Since", row.set_at)
        .keep("scope", scope.as_str())
        .keep("target", text.as_str())
        // Another stop for the same thing by now is another question.
        .keep("since", row.set_at.get().to_string())
        .note("Why it is over.")
        .at_once();
    let review = |_: &_| Ok(Review::new("", "Lift the stop").code("Setting a stop is fast, lifting one is checked."));
    run(&desk, sheet, review, async |form, by| {
        let was_set = desk.ops.accounts.lift_switch(by, target, form.get("note").to_owned()).await?;
        let said =
            if was_set { "The stop is lifted. Requests go through again." } else { "Somebody has lifted it already." };
        Ok(Done::to(BACK.0, said))
    })
    .await
}
