//! A new password, and the way back to an old address. All three begin with a link from a mail.

use axum::extract::Query;
use axum::http::StatusCode;
use blance_accounts::people::{Begun, EmailError, FORGOT_SAID, ForgotError, PasswordError, ResetPage};
use blance_common::Secret;
use blance_store::names::ResetPurpose;
use blance_ui::headers::Kind;
use serde::{Deserialize, Serialize};

use super::say::{Act, Post, Say, dead_link};
use super::side::Side;
use super::{Link, Marked, bot_check, has_mail, other_link, support};
use crate::base::{Anybody, F, Outcome, Sent, Who as _};

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Asked {
    sent: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Typed {
    email: String,
    #[serde(rename = "cf-turnstile-response")]
    check: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct NewPassword {
    #[serde(flatten)]
    link: Marked,
    password: String,
}

#[derive(Serialize)]
struct Forgot {
    door: &'static str,
    side: Side,
    says: Option<String>,
    email: F,
    bot_check: Option<String>,
}

#[derive(Serialize)]
struct Reset {
    door: &'static str,
    side: Side,
    link: String,
    purpose: &'static str,
    username: String,
    says: Option<String>,
    password: F,
}

pub(super) async fn forgot_page(who: Anybody, Query(asked): Query<Asked>) -> Outcome {
    if !has_mail(&who).await? {
        return no_mail(who).await;
    }
    if asked.sent.is_some() {
        let say = Say {
            door: "login",
            head: "Look into your mail",
            side: Side::reset(1),
            says: vec![
                FORGOT_SAID.to_owned(),
                "It works once, for 30 minutes. Nothing there after a few minutes? Look into your spam folder."
                    .to_owned(),
            ],
            act: Some(Act::new("/login", "Back to sign in")),
            other: Some(Act::new("/forgot", "Use another address")),
            ..Say::default()
        };
        return Ok(say.show(who.page("Look into your mail")).await);
    }
    show_forgot(who, StatusCode::OK, None, F::default()).await
}

/// One answer for every address (PAR-027).
pub(super) async fn forgot(form: Sent<Anybody, Typed>) -> Outcome {
    let (who, typed) = (form.who, form.fields);
    let error = match who.web().accounts.forgot(&typed.email, &typed.check, who.network()).await {
        Ok(()) => return Ok(who.go("/forgot?sent")),
        Err(ForgotError::NoMail) => return no_mail(who).await,
        Err(error) => error,
    };
    let (status, says, email) = match error {
        ForgotError::Address => (StatusCode::UNPROCESSABLE_ENTITY, None, F::wrong(typed.email, error.to_string())),
        ForgotError::CheckFailed => (StatusCode::UNPROCESSABLE_ENTITY, Some(error.to_string()), F::new(typed.email)),
        _ => (StatusCode::SERVICE_UNAVAILABLE, Some(error.to_string()), F::new(typed.email)),
    };
    show_forgot(who, status, says, email).await
}

async fn show_forgot(who: Anybody, status: StatusCode, says: Option<String>, email: F) -> Outcome {
    let bot_check = bot_check(&who);
    let kind = if bot_check.is_some() { Kind::BotCheck } else { Kind::Page };
    let shown = Forgot { door: "login", side: Side::reset(0), says, email, bot_check };
    Ok(who.page("Forgot password").status(status).kind(kind).show("web/auth/forgot.html", shown).await)
}

async fn no_mail(who: Anybody) -> Outcome {
    let says = match support(&who) {
        Some(address) => {
            format!("We cannot send reset links at the moment. Write to {address} from the address of your account.")
        }
        None => "We cannot send reset links at the moment. Try again later.".to_owned(),
    };
    let say = Say {
        door: "login",
        head: "Forgot password",
        side: Side::Stopped,
        says: vec![says],
        act: Act::support(&who, "Write to support"),
        other: Some(Act::new("/login", "Back to sign in")),
        ..Say::default()
    };
    Ok(say.show(who.page("Forgot password")).await)
}

/// The secret leaves the address with the first answer (PAR-029).
pub(super) async fn reset_page(who: Anybody, Query(link): Query<Link>) -> Outcome {
    if !link.t.is_empty() {
        let cookie = who.web().accounts.open_link(Begun::Reset, &who.stranger, &link.t).await?;
        who.set_cookies(cookie.as_slice());
        return Ok(who.go(if cookie.is_some() { "/reset" } else { "/reset?dead" }));
    }
    let found =
        if who.address().ends_with("?dead") { None } else { who.web().accounts.reset_page(&who.stranger).await? };
    match found {
        Some(page) => show_reset(who, page, StatusCode::OK, None, F::default()).await,
        None => {
            let page = who.page("This link no longer works");
            Ok(dead_link(&who, has_mail(&who).await?).show(page).await)
        }
    }
}

pub(super) async fn reset(form: Sent<Anybody, NewPassword>) -> Outcome {
    let (who, typed) = (form.who, form.fields);
    let accounts = &who.web().accounts;
    if let Some(answer) = other_link(&who, Begun::Reset, &typed.link) {
        return Ok(answer);
    }
    let Some(page) = accounts.reset_page(&who.stranger).await? else { return Ok(who.go("/reset?dead")) };
    let error = match accounts.reset_password(&who.stranger, &Secret::new(typed.password), who.network()).await {
        Ok(cookies) => {
            who.end_session().await?;
            who.set_cookies(&cookies);
            // PAR-024: the name is filled in already.
            return Ok(who.changed("/login", "Your password is saved. Sign in with it.", &page.username));
        }
        Err(error) => error,
    };
    match error {
        PasswordError::Store(error) => Err(error.into()),
        PasswordError::DeadLink => Ok(who.go("/reset?dead")),
        PasswordError::Rule(problem) => {
            let password = F::wrong("", problem.to_string());
            show_reset(who, page, StatusCode::UNPROCESSABLE_ENTITY, None, password).await
        }
        error => show_reset(who, page, StatusCode::SERVICE_UNAVAILABLE, Some(error.to_string()), F::default()).await,
    }
}

async fn show_reset(who: Anybody, page: ResetPage, status: StatusCode, says: Option<String>, password: F) -> Outcome {
    let (purpose, title) = match page.purpose {
        ResetPurpose::Set => ("set", "Choose your password"),
        ResetPurpose::Reset => ("reset", "Choose a new password"),
    };
    let link = who.web().accounts.link_mark(Begun::Reset, &who.stranger);
    let side = if purpose == "set" { Side::first_password() } else { Side::reset(2) };
    let shown = Reset { door: "login", side, link, purpose, username: page.username, says, password };
    Ok(who.page(title).status(status).show("web/auth/reset.html", shown).await)
}

/// The link in the mail to an address that was replaced.
pub(super) async fn undo_page(who: Anybody, Query(link): Query<Link>) -> Outcome {
    if !link.t.is_empty() {
        let cookie = who.web().accounts.open_link(Begun::Undo, &who.stranger, &link.t).await?;
        who.set_cookies(cookie.as_slice());
        return Ok(who.go(if cookie.is_some() { "/email/undo" } else { "/email/undo?dead" }));
    }
    let is_dead = who.address().ends_with("?dead");
    let found = if is_dead { None } else { who.web().accounts.undo_page(&who.stranger).await? };
    let page = who.page("Bring back your address");
    let Some(address) = found else {
        return Ok(dead_link(&who, has_mail(&who).await?).show(page).await);
    };
    let say = Say {
        door: "login",
        head: "Bring back your address",
        side: Side::rescue("Your old address"),
        says: vec![
            format!("{address} becomes the address of your account again."),
            "Everybody is signed out, also in the command line and the desktop app, and you choose a new password. Your own \
             API keys keep working: look at them afterwards and pause the ones you do not trust."
                .to_owned(),
        ],
        post: Some(Post { action: "/email/undo", words: "Bring it back", link: who.web().accounts.link_mark(Begun::Undo, &who.stranger) }),
        ..Say::default()
    };
    Ok(say.show(page).await)
}

pub(super) async fn undo(form: Sent<Anybody, Marked>) -> Outcome {
    let who = form.who;
    if let Some(answer) = other_link(&who, Begun::Undo, &form.fields) {
        return Ok(answer);
    }
    match who.web().accounts.undo_email(&who.stranger, who.network()).await {
        Ok(cookies) => {
            who.end_session().await?;
            who.set_cookies(&cookies);
            Ok(who.done("/reset", "Your old address is back. Choose a new password now."))
        }
        Err(EmailError::Store(error)) => Err(error.into()),
        Err(_) => Ok(who.go("/email/undo?dead")),
    }
}
