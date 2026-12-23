//! Signing in with name and password, and signing out.

use axum::extract::Query;
use axum::http::{HeaderName, StatusCode};
use blance_accounts::people::{SignIn, SignInError, SignUpDoor, return_to};
use blance_common::Secret;
use blance_ui::headers::Kind;
use serde::{Deserialize, Serialize};

use super::{bot_check, has_mail};
use crate::base::{Answer, F, Outcome, Sent, SignedIn, SignedOut, Who as _};

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Asked {
    /// `1`: the session has ended; `twice`: two browsers used it; `out`: signed out just now.
    ended: String,
    return_to: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Typed {
    login: String,
    password: String,
    return_to: String,
    #[serde(rename = "cf-turnstile-response")]
    check: String,
}

#[derive(Default, Serialize)]
struct Shown {
    door: &'static str,
    says: Option<String>,
    wrong: bool,
    fields: Fields,
    return_to: Option<String>,
    mail_on: bool,
    open: bool,
    bot_check: Option<String>,
}

#[derive(Default, Serialize)]
struct Fields {
    login: F,
    password: F,
}

pub(super) async fn page(who: SignedOut, Query(asked): Query<Asked>) -> Outcome {
    let says = match asked.ended.as_str() {
        "" => None,
        "twice" => Some("You were signed out because this session was used twice. Sign in again."),
        "out" => Some("You are signed out."),
        _ => Some("Your session has ended. Sign in again."),
    };
    // The name comes along after a new password was chosen.
    let fields = Fields { login: F::new(who.what_changed().unwrap_or_default()), ..Fields::default() };
    let shown =
        Shown { fields, says: says.map(str::to_owned), return_to: return_to(&asked.return_to), ..Shown::default() };
    show(who, StatusCode::OK, shown).await
}

pub(super) async fn send(form: Sent<SignedOut, Typed>) -> Outcome {
    let (who, typed) = (form.who, form.fields);
    let ask = SignIn {
        name: typed.login.clone(),
        password: Secret::new(typed.password),
        check: typed.check,
        return_to: typed.return_to.clone(),
    };
    let accounts = &who.web().accounts;
    let error = match accounts.sign_in(ask, &who.stranger, who.headers(), who.network()).await {
        Ok(signed_in) => {
            who.set_cookies(&signed_in.set_cookies);
            let says = "Your account is open again. It will not be erased.";
            return Ok(if signed_in.is_reopened { who.done(&signed_in.to, says) } else { who.go(&signed_in.to) });
        }
        Err(SignInError::Store(error)) => return Err(error.into()),
        Err(error) => error,
    };
    let (login, says) = (F::new(typed.login), Some(error.to_string()));
    let shown = match &error {
        SignInError::NoName => {
            Shown { fields: Fields { login: F { error: says, ..login }, ..Fields::default() }, ..Shown::default() }
        }
        SignInError::NoPassword => {
            Shown { fields: Fields { login, password: F { error: says, ..F::default() } }, ..Shown::default() }
        }
        _ => Shown { says, wrong: true, fields: Fields { login, ..Fields::default() }, ..Shown::default() },
    };
    // Whether this account needs the check is said for every name alike, so it tells nothing about it.
    let needs_check = matches!(error, SignInError::CheckNeeded | SignInError::CheckFailed);
    let bot_check = if needs_check { bot_check(&who) } else { None };
    let status = StatusCode::from_u16(error.status()).unwrap_or(StatusCode::UNPROCESSABLE_ENTITY);
    show(who, status, Shown { return_to: return_to(&typed.return_to), bot_check, ..shown }).await
}

async fn show(who: SignedOut, status: StatusCode, shown: Shown) -> Outcome {
    let door = who.web().accounts.sign_up_door().await?;
    let mail_on = has_mail(&who).await?;
    let shown = Shown { door: "signup", mail_on, open: door == SignUpDoor::Open, ..shown };
    let kind = if shown.bot_check.is_some() { Kind::BotCheck } else { Kind::Page };
    Ok(who.page("Sign in").status(status).kind(kind).show("web/auth/login.html", shown).await)
}

/// Ends the session on the server and empties what the browser keeps of us.
pub(super) async fn sign_out(form: Sent<SignedIn, ()>) -> Outcome {
    const CLEAR: HeaderName = HeaderName::from_static("clear-site-data");
    let who = form.who;
    let cookies = who.web().accounts.sign_out(&who.visit).await?;
    let answer: Answer = who.go("/login?ended=out");
    // It also takes the cookie with the theme. The account has it.
    let answer = answer.with(CLEAR, "\"cookies\", \"storage\"");
    who.set_cookies(&cookies);
    Ok(answer)
}
