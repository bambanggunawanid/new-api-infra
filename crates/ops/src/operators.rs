//! `/operators`: who runs the service. Everybody sees the list; only owners change it, each time with a fresh code.

use std::sync::Arc;

use axum::Router;
use axum::extract::Path;
use axum::routing::get;
use blance_accounts::Role;
use blance_accounts::operators::OperatorView;
use blance_store::names::OperatorState;
use blance_ui::Section;
use serde_json::json;

use crate::act::{Choice, Done, Input, Review, Sheet, run};
use crate::desk::{Answer, Desk};
use crate::fault::Fault;
use crate::fields::piece;
use crate::{Ops, words};

pub(crate) fn routes() -> Router<Arc<Ops>> {
    Router::new()
        .route("/operators", get(list))
        .route("/operators/invite", get(invite).post(invite))
        .route("/operators/{name}/role", get(role).post(role))
        .route("/operators/{name}/login", get(login).post(login))
        .route("/operators/{name}/off", get(off).post(off))
        .route("/operators/{name}/reset-2fa", get(reset).post(reset))
}

const BACK: (&str, &str) = ("/operators", "Operators");
const OWNERS_CODE: &str = "Changes to operators need one.";

async fn list(desk: Desk) -> Answer {
    let me = &desk.visit.operator.name;
    let operators = desk.ops.accounts.operators().await?;
    let owners = operators.iter().filter(|o| o.state == OperatorState::Active && o.role == Role::Owner).count();
    let rows: Vec<_> = operators
        .iter()
        .map(|o| {
            json!({
                "name": o.name, "href": format!("/operators/{}", piece(&o.name)), "is_me": o.name == *me,
                "role": if o.role == Role::Owner { "Owner" } else { "Staff" }, "state": words::operator(o.state),
                "is_active": o.state == OperatorState::Active, "is_off": o.state == OperatorState::Off,
                "login": o.tailnet_login, "has_second_factor": o.has_second_factor,
                "last_sign_in_at": o.last_sign_in_at, "created_at": o.created_at,
            })
        })
        .collect();
    let data = json!({"rows": rows, "owners": owners, "may": desk.is_owner()});
    desk.page(Section::None, "Operators", "ops/operators.html", data).await
}

async fn find(desk: &Desk, name: &str) -> Result<OperatorView, Fault> {
    let all = desk.ops.accounts.operators().await?;
    all.into_iter().find(|operator| operator.name == name).ok_or(Fault::NotFound)
}

fn roles() -> Vec<Choice> {
    vec![
        Choice::new("staff", "Staff")
            .note("Reads everything but secrets. Decides payments and adds credit, up to Rp\u{a0}1.000.000 a day. Stops a key, an account, a model, a provider. Makes customers, changes their name and language, helps them back in. Ends only stops of their own."),
        Choice::new("owner", "Owner")
            .note("Everything else too: takes credit, closes and erases, limits, countries, models, prices, providers, settings, codes, operators."),
    ]
}

async fn invite(desk: Desk) -> Answer {
    let sheet = Sheet::new(Section::None, BACK, "Invite an operator", "They get a link that works once.")
        .ask(Input::text("name", "Name").hint("How the log names them. Small letters, digits and hyphens."))
        .ask(Input::choices("role", "What may they do?", roles()).value("staff"))
        .next("Review the invitation")
        .for_owners()
        .says("You get a link, shown once. It opens only inside the private network and works for 30 minutes.")
        .says("They choose a password and set up a second factor. Nothing works for them before that.");
    let review = |form: &crate::fields::Fields| {
        let role = Role::parse(form.get("role")).unwrap_or(Role::Staff);
        Ok(Review::new(format!("Invite {} as {}?", form.get("name"), words::role(role)), "Make the invitation")
            .fact("Name", form.get("name"))
            .fact("Role", if role == Role::Owner { "Owner" } else { "Staff" })
            .code(OWNERS_CODE))
    };
    run(&desk, sheet, review, async |form, by| {
        let role = Role::parse(form.get("role")).unwrap_or(Role::Staff);
        let made = desk.ops.accounts.invite_operator(by, form.get("name").to_owned(), role).await?;
        let data = json!({
            "back": BACK, "head": format!("The invitation for {}.", made.name), "rest": "It is shown only now.",
            "label": "Link", "secret": made.link.expose(), "until": made.expires_at,
            "says": "Send it on a way that only they can read. It opens inside the private network.",
        });
        Ok(Done::Page(desk.page(Section::None, "Invitation", "ops/secret.html", data).await?))
    })
    .await
}

async fn role(desk: Desk, Path(name): Path<String>) -> Answer {
    let who = find(&desk, &name).await?;
    let other = if who.role == Role::Owner { Role::Staff } else { Role::Owner };
    let sheet =
        Sheet::new(Section::None, BACK, format!("Make {name} {}?", words::role(other)), "").for_owners().at_once();
    let review = |_: &_| {
        let word = |role| if role == Role::Owner { "Owner" } else { "Staff" };
        Ok(Review::new("", format!("Make {name} {}", words::role(other)))
            .change("Role", word(who.role), word(other))
            .says("It counts with their next click.")
            .code(OWNERS_CODE))
    };
    run(&desk, sheet, review, async |_, by| {
        desk.ops.accounts.set_operator_role(by, name.clone(), who.role, other).await?;
        Ok(Done::to(BACK.0, format!("{name} is {} now.", words::role(other))))
    })
    .await
}

async fn login(desk: Desk, Path(name): Path<String>) -> Answer {
    let who = find(&desk, &name).await?;
    let sheet = Sheet::new(Section::None, BACK, format!("The network login of {name}"), "")
        .ask(
            Input::text("login", "Login in the private network")
                .value(who.tailnet_login.clone().unwrap_or_default())
                .hint("Only devices of this login can be used. Empty: any device in the private network.")
                .optional(),
        )
        .for_owners()
        .at_once();
    let is_me = name == desk.visit.operator.name;
    let here = desk.visit.tailnet_login.clone().unwrap_or_else(|| "none".to_owned());
    let review = |_: &_| {
        let review = Review::new("", "Save the login").code(OWNERS_CODE);
        Ok(if is_me { review.fact("You are here with", here.as_str()) } else { review })
    };
    run(&desk, sheet, review, async |form, by| {
        desk.ops.accounts.set_operator_login(by, name.clone(), form.some("login")).await?;
        Ok(Done::to(BACK.0, format!("The login of {name} is saved.")))
    })
    .await
}

async fn off(desk: Desk, Path(name): Path<String>) -> Answer {
    let who = find(&desk, &name).await?;
    let sheet = Sheet::new(Section::None, BACK, format!("Switch {name} off?"), "They are signed out at once.")
        .made_from(words::operator(who.state).1)
        .for_owners()
        .at_once();
    let review = |_: &_| {
        Ok(Review::new("", format!("Switch {name} off"))
            .change("State", "Active", "Off")
            .says("What they did stays in the log. A new invitation switches them on again.")
            .danger()
            .code(OWNERS_CODE))
    };
    run(&desk, sheet, review, async |_, by| {
        desk.ops.accounts.switch_operator_off(by, name.clone()).await?;
        Ok(Done::to(BACK.0, format!("{name} is off and signed out everywhere.")))
    })
    .await
}

async fn reset(desk: Desk, Path(name): Path<String>) -> Answer {
    let who = find(&desk, &name).await?;
    let sheet = Sheet::new(Section::None, BACK, format!("Remove the second factor of {name}?"), "")
        .made_from(if who.has_second_factor { "has one" } else { "has none" })
        .for_owners()
        .at_once();
    let review = |_: &_| {
        Ok(Review::new("", "Remove the second factor")
            .fact("Operator", name.as_str())
            .says("Make sure it is really them who asks. Their next sign-in begins with setting up a new one.")
            .danger()
            .code(OWNERS_CODE))
    };
    run(&desk, sheet, review, async |_, by| {
        desk.ops.accounts.reset_operator_second_factor(by, name.clone()).await?;
        Ok(Done::to(BACK.0, format!("The second factor of {name} is removed.")))
    })
    .await
}
