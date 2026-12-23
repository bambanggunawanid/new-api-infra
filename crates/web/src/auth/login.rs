//! Signing in with name and password, and signing out.

use axum::extract::Query;
use axum::http::{HeaderName, StatusCode};
use blance_accounts::people::{SignIn, SignInError, SignUpDoor, return_to};
use blance_common::Secret;
use blance_ui::headers::Kind;
use serde::{Deserialize, Serialize};

use super::say::{Act, Say};
use super::side::Side;
use super::{bot_check, clock, has_mail};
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
    side: Side,
    says: Option<String>,
    wrong: bool,
    fields: Fields,
    return_to: Option<String>,
    mail_on: bool,
    open: bool,
    bot_check: Option<String>,
    /// No password is taken from this browser for a while.
    waits: bool,
    /// What helps meanwhile.
    repair: Option<Act>,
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
        Err(SignInError::OnHold) => return Ok(on_hold(&who).await),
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
        SignInError::Wait(_) | SignInError::UntilReset => {
            let (says, repair) = way_out(&who, &error).await?;
            let fields = Fields { login, ..Fields::default() };
            Shown { says: Some(says), wrong: true, waits: true, repair, fields, ..Shown::default() }
        }
        _ => Shown { says, wrong: true, fields: Fields { login, ..Fields::default() }, ..Shown::default() },
    };
    // Whether this account needs the check is said for every name alike, so it tells nothing about it.
    let needs_check = matches!(error, SignInError::CheckNeeded | SignInError::CheckFailed);
    let bot_check = if needs_check { bot_check(&who) } else { None };
    let status = StatusCode::from_u16(error.status()).unwrap_or(StatusCode::UNPROCESSABLE_ENTITY);
    show(who, status, Shown { return_to: return_to(&typed.return_to), bot_check, ..shown }).await
}

/// Nobody knows here whether the account exists, so this is said for every name alike. Without mail there is no link for a
/// new password, and support is the way.
async fn way_out(who: &SignedOut, error: &SignInError) -> Result<(String, Option<Act>), Answer> {
    let until = match error {
        SignInError::Wait(wait) => {
            format!("Too many attempts. Try again at {}", clock(who.web().store.now().plus(*wait)))
        }
        _ => "Too many attempts".to_owned(),
    };
    if has_mail(who).await? {
        let says = match error {
            SignInError::Wait(_) => format!("{until}, or choose a new password now."),
            _ => format!("{until}. Choose a new password to sign in from this browser."),
        };
        return Ok((says, Some(Act::new("/forgot", "Reset your password"))));
    }
    let support = Act::support(who, "Write to support");
    let or = if support.is_some() { ", or write to support" } else { "" };
    Ok((format!("{until}{or}."), support))
}

/// Only after the right password. The money of the customer is in this account, so the page says what happens to it.
async fn on_hold(who: &SignedOut) -> Answer {
    let say = Say {
        head: "Your account is on hold",
        side: Side::Stopped,
        says: vec!["Requests with your keys are refused and cost nothing. Your balance stays as it is.".to_owned()],
        act: Act::support(who, "Write to support"),
        other: Some(Act::new("/login", "Sign in with another account")),
        ..Say::default()
    };
    say.show(who.page("Your account is on hold").status(StatusCode::FORBIDDEN)).await
}

async fn show(who: SignedOut, status: StatusCode, shown: Shown) -> Outcome {
    let door = who.web().accounts.sign_up_door().await?;
    let mail_on = has_mail(&who).await?;
    let open = door == SignUpDoor::Open;
    let shown = Shown { door: if open { "signup" } else { "" }, mail_on, open, ..shown };
    let kind = if shown.bot_check.is_some() { Kind::BotCheck } else { Kind::Page };
    Ok(who.page("Sign in").status(status).kind(kind).show("web/auth/login.html", shown).await) // names-ok: a file
}

/// Ends the session on the server and empties what scripts of ours keep in the browser.
pub(super) async fn sign_out(form: Sent<SignedIn, ()>) -> Outcome {
    // Not the cookies: the one that says that this browser has signed in before keeps strangers, who try passwords for this
    // account, from locking its owner out.
    const CLEAR: HeaderName = HeaderName::from_static("clear-site-data");
    let who = form.who;
    let cookies = who.web().accounts.sign_out(&who.visit).await?;
    let answer: Answer = who.go("/login?ended=out");
    let answer = answer.with(CLEAR, "\"storage\"");
    who.set_cookies(&cookies);
    Ok(answer)
}
