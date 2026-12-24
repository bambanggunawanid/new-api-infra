//! `/me`: the operator's own password, recovery codes, sessions and theme (PAR-165).

use std::sync::Arc;

use axum::Router;
use axum::routing::get;
use blance_common::Secret;
use blance_ui::Section;
use http::HeaderValue;
use serde_json::json;

use crate::act::{Done, Input, No, Review, Sheet, run};
use crate::desk::{Answer, Desk};
use crate::{Ops, words};

pub(crate) fn routes() -> Router<Arc<Ops>> {
    Router::new()
        .route("/me", get(page))
        .route("/me/password", get(password).post(password))
        .route("/me/codes", get(codes).post(codes))
        .route("/me/sign-out-others", get(others).post(others))
        .route("/me/theme", axum::routing::post(theme))
}

const BACK: (&str, &str) = ("/me", "Your sign-in");

async fn page(desk: Desk) -> Answer {
    let (sessions, codes_left) = desk.ops.accounts.ops_sessions(&desk.visit).await?;
    let sessions: Vec<_> = sessions
        .iter()
        .map(|s| {
            json!({
                "is_this": s.is_this, "created_at": s.created_at, "last_seen_at": s.last_seen_at, "ip": s.tailnet_ip,
                "login": s.tailnet_login, "program": s.user_agent,
            })
        })
        .collect();
    let me = &desk.visit.operator;
    let data = json!({
        "name": me.name, "role": words::role(me.role), "sessions": sessions, "codes_left": codes_left,
        "login": desk.visit.tailnet_login, "ip": desk.visit.tailnet_ip,
    });
    desk.page(Section::None, "Your sign-in", "ops/me.html", data).await
}

async fn password(desk: Desk) -> Answer {
    let sheet = Sheet::new(Section::None, BACK, "Change your password", "All other sessions end.")
        .ask(Input::secret("password", "New password").hint("15 to 128 characters."))
        .ask(Input::secret("again", "The same once more"))
        .at_once();
    let review = |_: &_| Ok(Review::new("", "Change the password").code("Only you can do this."));
    run(&desk, sheet, review, async |form, _| {
        if form.exact("password") != form.exact("again") {
            return Err(No::Fields(vec![blance_accounts::Field::new("again", "This is not the same password.")]));
        }
        let password = Secret::new(form.exact("password").to_owned());
        desk.ops.accounts.change_ops_password(&desk.visit, form.get("code"), password).await?;
        Ok(Done::to("/me", "Your password is changed. All other sessions have ended."))
    })
    .await
}

async fn codes(desk: Desk) -> Answer {
    let sheet = Sheet::new(Section::None, BACK, "Make new recovery codes", "The old ones stop working.").at_once();
    let review = |_: &_| Ok(Review::new("", "Make 10 new codes").code("Only you can do this."));
    run(&desk, sheet, review, async |form, _| {
        let codes = desk.ops.accounts.new_ops_recovery_codes(&desk.visit, form.get("code")).await?;
        let codes: Vec<&str> = codes.0.iter().map(|code| code.expose().as_str()).collect();
        let data = json!({"address": null, "secret": null, "code": null, "codes": codes});
        Ok(Done::Page(desk.page(Section::None, "Your recovery codes", "ops/set_up.html", data).await?))
    })
    .await
}

async fn others(desk: Desk) -> Answer {
    let sheet = Sheet::new(Section::None, BACK, "Sign out your other sessions?", "This one stays.").at_once();
    let review = |_: &_| Ok(Review::new("", "Sign out the others"));
    run(&desk, sheet, review, async |_, _| {
        let ended = desk.ops.accounts.ops_sign_out_others(&desk.visit).await?;
        let ended = blance_money::text::plural(ended.into(), "other session has", "other sessions have");
        Ok(Done::to("/me", format!("{ended} ended.")))
    })
    .await
}

/// The theme is only a cookie: it belongs to the browser and not to the person.
async fn theme(desk: Desk) -> Answer {
    let form = desk.around.form.clone().unwrap_or_default();
    let mut response = desk.go("/me", "The theme is saved in this browser.")?;
    let cookie = match form.get("theme") {
        theme @ ("light" | "dark") => format!("theme={theme}; Max-Age=31536000; Path=/; Secure; SameSite=Lax"),
        _ => "theme=; Max-Age=0; Path=/; Secure; SameSite=Lax".to_owned(),
    };
    if let Ok(cookie) = HeaderValue::from_str(&cookie) {
        response.headers_mut().append(http::header::SET_COOKIE, cookie);
    }
    Ok(response)
}
