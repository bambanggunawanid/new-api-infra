//! Signing in with a second factor, and the first steps of somebody who was invited (accounts.md 7.1).

use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use blance_accounts::operators::{OpsSignIn, Ticket};
use blance_accounts::{OpsError, SetCookie};
use blance_common::Secret;
use http::header::SET_COOKIE;
use http::{HeaderMap, HeaderValue, StatusCode};
use serde::Serialize;
use serde_json::json;

use crate::desk::{Answer, Desk, frame};
use crate::door::{self, Around, return_to};
use crate::fault::Fault;
use crate::fields::address;
use crate::{Ops, flash, words};

pub(crate) fn routes() -> Router<Arc<Ops>> {
    Router::new()
        .route("/login", get(login).post(check_password))
        .route("/login/code", get(code).post(check_code))
        .route("/invite", get(invite).post(accept))
        .route("/setup-2fa", get(set_up).post(confirm))
        .route("/logout", post(sign_out))
}

/// A page before the sign-in: the shell without the navigation.
fn page(ops: &Ops, around: &Around, status: StatusCode, title: &str, template: &str, data: impl Serialize) -> Answer {
    let html = ops.engine()?.page(template, &frame(ops, around, title), data)?;
    Ok((status, Html(html)).into_response())
}

/// What the page says about a refusal. What is broken or out of date goes on as a fault.
fn says(error: OpsError) -> Result<String, Fault> {
    match error {
        OpsError::Store(_) | OpsError::NotFound(_) | OpsError::SignedOut => Err(error.into()),
        error => Ok(error.to_string()),
    }
}

/// Back to the beginning, because the sign-in took longer than it may.
fn again(ops: &Ops) -> Response {
    let text = "That took too long. Begin with your name again.".to_owned();
    door::go(ops, "/login", Some(&blance_ui::Flash { ok: false, text }))
}

async fn login(State(ops): State<Arc<Ops>>, around: Around) -> Answer {
    if around.visit.is_some() {
        return Ok(door::go(&ops, return_to(around.query.get("next")), None));
    }
    let next = return_to(around.query.get("next")).to_owned();
    show_login(&ops, &around, StatusCode::OK, "", None, &next)
}

fn show_login(ops: &Ops, around: &Around, status: StatusCode, name: &str, error: Option<&str>, next: &str) -> Answer {
    let data = json!({
        "step": "name", "next": next, "error": error,
        "name": {"value": name, "error": null}, "password": {"value": "", "error": null}, "code": null, "invited": null,
    });
    page(ops, around, status, "Sign in", "ops/sign_in.html", data)
}

async fn check_password(State(ops): State<Arc<Ops>>, around: Around) -> Answer {
    let form = around.form.clone().unwrap_or_default();
    let (name, next) = (form.get("name").to_owned(), return_to(form.get("next")).to_owned());
    let password = Secret::new(form.exact("password").to_owned());
    let refused = |text: &str| show_login(&ops, &around, StatusCode::UNPROCESSABLE_ENTITY, &name, Some(text), &next);
    let (ticket, to) = match ops.accounts.ops_sign_in(&name, password, &around.peer).await {
        Ok(OpsSignIn::Code(ticket)) => (ticket, address("/login/code", &[("next", next.trim_start_matches('/'))])),
        Ok(OpsSignIn::SetUp(ticket)) => (ticket, "/setup-2fa".to_owned()),
        Ok(OpsSignIn::Wrong) => return refused("Name or password is wrong."),
        Ok(OpsSignIn::Wait(wait)) => return refused(&OpsError::Wait(wait).to_string()),
        Err(error) => return refused(&says(error)?),
    };
    let mut response = door::go(&ops, &to, None);
    SetCookie::put(&[ticket.set_cookie()], response.headers_mut());
    Ok(response)
}

/// The address of the page before the sign-in, without the slash that would make it look like another website.
fn wish(around: &Around) -> String {
    let form = around.form.as_ref().unwrap_or(&around.query);
    return_to(&format!("/{}", form.get("next").trim_start_matches('/'))).to_owned()
}

fn show_code(ops: &Ops, around: &Around, status: StatusCode, error: Option<&str>) -> Answer {
    let data = json!({
        "step": "code", "next": wish(around), "error": null, "name": null, "password": null,
        "code": {"value": "", "error": error}, "invited": null,
    });
    page(ops, around, status, "Your code", "ops/sign_in.html", data)
}

async fn code(State(ops): State<Arc<Ops>>, around: Around, headers: HeaderMap) -> Answer {
    if Ticket::read(&headers).is_none() {
        return Ok(again(&ops));
    }
    show_code(&ops, &around, StatusCode::OK, None)
}

async fn check_code(State(ops): State<Arc<Ops>>, around: Around, headers: HeaderMap) -> Answer {
    let Some(ticket) = Ticket::read(&headers) else { return Ok(again(&ops)) };
    let form = around.form.clone().unwrap_or_default();
    match ops.accounts.ops_sign_in_code(&ticket, form.get("code"), &around.peer).await {
        Ok(signed_in) => {
            let left = signed_in.recovery_left.map(|left| {
                let left = blance_money::text::plural(left.into(), "recovery code", "recovery codes");
                format!("You are signed in. {left} left. New ones are made on your own page.")
            });
            let flash = left.map(|text| blance_ui::Flash { ok: true, text });
            let mut response = door::go(&ops, &wish(&around), flash.as_ref());
            SetCookie::put(&signed_in.set_cookies, response.headers_mut());
            Ok(response)
        }
        Err(OpsError::SignedOut) => Ok(again(&ops)),
        Err(error) => show_code(&ops, &around, StatusCode::UNPROCESSABLE_ENTITY, Some(&says(error)?)),
    }
}

/// Holds the invitation while its page is open, so that the address does not.
const INVITE: &str = "__Host-invite";

/// The link leads here with its secret. It moves into a cookie at once: an address stays in the history of the browser, and
/// a page that hides its address from others cannot send a form that says where it comes from.
async fn invite(State(ops): State<Arc<Ops>>, around: Around, headers: HeaderMap) -> Answer {
    let token = around.query.get("t");
    if token.is_empty() {
        let token = flash::cookie(&headers, INVITE).unwrap_or_default().to_owned();
        return show_invite(&ops, &around, StatusCode::OK, &token, None).await;
    }
    let token: String =
        token.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).take(200).collect();
    let mut response = door::go(&ops, "/invite", None);
    keep_invite(&mut response, &format!("{token}; Max-Age=1800"));
    Ok(response)
}

fn keep_invite(response: &mut Response, value: &str) {
    if let Ok(cookie) = HeaderValue::from_str(&format!("{INVITE}={value}; Path=/; Secure; HttpOnly; SameSite=Strict")) {
        response.headers_mut().append(SET_COOKIE, cookie);
    }
}

async fn show_invite(ops: &Ops, around: &Around, status: StatusCode, token: &str, error: Option<&str>) -> Answer {
    let Some(invite) = ops.accounts.open_invite(token).await? else {
        let head = "This invitation does not work any more.";
        let says = "It was used, or it is older than 30 minutes. Ask an owner for a new one.";
        return Ok(crate::fault::Failed::new(StatusCode::NOT_FOUND, head, says).into_response());
    };
    let data = json!({
        "step": "invite", "next": "", "error": null, "name": null, "code": null,
        "password": {"value": "", "error": error},
        "invited": {"name": invite.name, "role": words::role(invite.role), "login": around.peer.login},
    });
    page(ops, around, status, "Your invitation", "ops/sign_in.html", data)
}

async fn accept(State(ops): State<Arc<Ops>>, around: Around, headers: HeaderMap) -> Answer {
    let form = around.form.clone().unwrap_or_default();
    let token = flash::cookie(&headers, INVITE).unwrap_or_default();
    let password = Secret::new(form.exact("password").to_owned());
    let accepted = ops.accounts.accept_invite(token, password, &around.peer, form.is("keep_login")).await;
    match accepted {
        Ok(ticket) => {
            let mut response = door::go(&ops, "/setup-2fa", None);
            keep_invite(&mut response, "; Max-Age=0");
            SetCookie::put(&[ticket.set_cookie()], response.headers_mut());
            Ok(response)
        }
        Err(error) => {
            let says = says(error)?;
            show_invite(&ops, &around, StatusCode::UNPROCESSABLE_ENTITY, token, Some(&says)).await
        }
    }
}

async fn set_up(State(ops): State<Arc<Ops>>, around: Around, headers: HeaderMap) -> Answer {
    show_set_up(&ops, &around, &headers, StatusCode::OK, None).await
}

async fn show_set_up(
    ops: &Ops,
    around: &Around,
    headers: &HeaderMap,
    status: StatusCode,
    error: Option<&str>,
) -> Answer {
    let Some(ticket) = Ticket::read(headers) else { return Ok(again(ops)) };
    let setup = match ops.accounts.second_factor(&ticket).await {
        Ok(setup) => setup,
        Err(OpsError::SignedOut) => return Ok(again(ops)),
        Err(error) => return Err(error.into()),
    };
    let data = json!({
        "address": setup.address.expose(), "secret": setup.secret.expose(),
        "code": {"value": "", "error": error}, "codes": null,
    });
    page(ops, around, status, "Your second factor", "ops/set_up.html", data)
}

async fn confirm(State(ops): State<Arc<Ops>>, around: Around, headers: HeaderMap) -> Answer {
    let Some(ticket) = Ticket::read(&headers) else { return Ok(again(&ops)) };
    let form = around.form.clone().unwrap_or_default();
    match ops.accounts.confirm_second_factor(&ticket, form.get("code"), &around.peer).await {
        Ok((signed_in, codes)) => {
            let codes: Vec<&str> = codes.0.iter().map(|code| code.expose().as_str()).collect();
            let data = json!({"address": null, "secret": null, "code": null, "codes": codes});
            let mut response = page(&ops, &around, StatusCode::OK, "Your recovery codes", "ops/set_up.html", data)?;
            SetCookie::put(&signed_in.set_cookies, response.headers_mut());
            Ok(response)
        }
        Err(OpsError::SignedOut) => Ok(again(&ops)),
        Err(error) => {
            let says = says(error)?;
            show_set_up(&ops, &around, &headers, StatusCode::UNPROCESSABLE_ENTITY, Some(&says)).await
        }
    }
}

async fn sign_out(desk: Desk) -> Answer {
    desk.ops.accounts.ops_sign_out(&desk.visit).await?;
    let flash = blance_ui::Flash { ok: true, text: "You are signed out.".to_owned() };
    let mut response = door::go(&desk.ops, "/login", Some(&flash));
    let clear = "__Host-ops=; Max-Age=0; Path=/; Secure; HttpOnly; SameSite=Strict";
    response.headers_mut().append(SET_COOKIE, HeaderValue::from_static(clear));
    response.headers_mut().insert("clear-site-data", HeaderValue::from_static("\"cache\""));
    Ok(response)
}
