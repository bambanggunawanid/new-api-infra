//! The one gate of the operators' door. Everything that must hold for every address is here and nowhere else:
//!
//! * the peer is our proxy inside the private network, and the host is ours (35-security.md 11);
//! * a page needs a session; without one it leads to the sign-in and back;
//! * every POST comes from our own page, and with a session it carries that session's token (35-security.md 6);
//! * the session's new cookies, the security headers and a page around every error.

use std::net::SocketAddr;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{ConnectInfo, Path, Request, State};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;
use blance_accounts::operators::OpsPeer;
use blance_accounts::{OpsVisit, SetCookie};
use blance_common::random_base62;
use blance_ui::{Flash, ThemeChoice, headers};
use http::header::{CACHE_CONTROL, CONTENT_TYPE, HOST, LOCATION, SET_COOKIE};
use http::{HeaderValue, Method, StatusCode, Uri};

use crate::fault::{Failed, Fault};
use crate::fields::{Fields, address};
use crate::{Ops, desk, flash};

/// The largest form is a price with a long note.
const MOST_BODY: usize = 256 * 1024;
const MOST_TIME: Duration = Duration::from_secs(20);

/// What the door knows about a request. Every page finds it in the extensions.
#[derive(Clone, Debug)]
pub(crate) struct Around {
    pub peer: OpsPeer,
    pub visit: Option<OpsVisit>,
    pub flash: Option<Flash>,
    pub theme: Option<ThemeChoice>,
    /// Of the page itself: where its own form goes.
    pub path: String,
    pub query: Fields,
    /// The fields of the form, when this is a POST.
    pub form: Option<Fields>,
    /// For the page that says something is broken, and for the log.
    pub id: String,
}

/// Pages that work without a session.
fn is_open(path: &str) -> bool {
    matches!(path, "/login" | "/login/code" | "/invite" | "/setup-2fa")
}

fn is_file(path: &str) -> bool {
    path.starts_with("/assets/") || matches!(path, "/favicon.svg" | "/apple-touch-icon.png")
}

pub(crate) async fn door(State(ops): State<Arc<Ops>>, request: Request, next: Next) -> Response {
    let (mut parts, body) = request.into_parts();
    let peer = parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|info| info.0.ip());
    let peer = peer.and_then(|ip| OpsPeer::from_proxy(&parts.headers, ip.to_canonical(), ops.config.proxy).ok());
    let Some(peer) = peer else { return (StatusCode::FORBIDDEN, "Not from here").into_response() };
    if !is_our_host(&ops, &parts.headers, &parts.uri) {
        return (StatusCode::MISDIRECTED_REQUEST, "Not this host").into_response();
    }
    if is_file(parts.uri.path()) {
        return next.run(Request::from_parts(parts, body)).await;
    }
    let mut around = Around {
        peer,
        visit: None,
        flash: flash::read(&ops.store().vault(), ops.store().now(), &parts.headers),
        theme: flash::cookie(&parts.headers, "theme").and_then(ThemeChoice::parse),
        path: parts.uri.path().to_owned(),
        query: Fields::parse(parts.uri.query().unwrap_or_default().as_bytes()),
        form: None,
        id: random_base62(16),
    };
    match ops.accounts.ops_visit(&parts.headers, &around.peer).await {
        Ok(visit) => around.visit = visit,
        Err(error) => return finish(&ops, &around, Fault::Store(error).into_response(), &parts.uri),
    }
    let is_post = parts.method == Method::POST;
    if is_post {
        match read_form(&ops, &around, &parts.headers, body).await {
            Ok(form) => around.form = Some(form),
            Err(failed) => return finish(&ops, &around, failed.into_response(), &parts.uri),
        }
    }
    let response = if around.visit.is_none() && !is_open(parts.uri.path()) {
        to_sign_in(&parts.uri, is_post)
    } else {
        parts.extensions.insert(around.clone());
        let response = next.run(Request::from_parts(parts.clone(), Body::empty())).await;
        if is_post {
            ops.counted.forget().await;
        }
        response
    };
    finish(&ops, &around, response, &parts.uri)
}

fn is_our_host(ops: &Ops, headers: &http::HeaderMap, uri: &Uri) -> bool {
    let named = headers.get(HOST).and_then(|host| host.to_str().ok()).or_else(|| uri.authority().map(|a| a.as_str()));
    named.is_some_and(|host| host.eq_ignore_ascii_case(&ops.config.ops.authority()))
}

/// Reads a form and checks where it comes from. No handler sees a form that did not pass here.
async fn read_form(ops: &Ops, around: &Around, headers: &http::HeaderMap, body: Body) -> Result<Fields, Failed> {
    let kind = headers.get(CONTENT_TYPE).and_then(|kind| kind.to_str().ok()).unwrap_or_default();
    if !kind.starts_with("application/x-www-form-urlencoded") {
        let says = "Only the forms of this console are read here. Nothing was changed.";
        return Err(Failed::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, "This is not a form.", says));
    }
    let too_large = |_| {
        let says = "Shorten the longest field and send it again. Nothing was changed.";
        Failed::new(StatusCode::PAYLOAD_TOO_LARGE, "This form is too long.", says)
    };
    let too_slow = |_| {
        let says = "The form did not arrive in time. Send it again. Nothing was changed.";
        Failed::new(StatusCode::REQUEST_TIMEOUT, "This took too long.", says)
    };
    let body = tokio::time::timeout(MOST_TIME, to_bytes(body, MOST_BODY)).await.map_err(too_slow)?;
    let form = Fields::parse(&body.map_err(too_large)?);
    let checked = match &around.visit {
        Some(visit) => ops.accounts.check_ops_form(visit, headers, form.get("_csrf")),
        None => ops.accounts.check_ops_source(headers),
    };
    checked.map_err(|error| {
        let status = StatusCode::from_u16(error.status()).unwrap_or(StatusCode::FORBIDDEN);
        let says = "Go back, load the page again and send it once more. Nothing was changed.";
        Failed::new(status, "This form is out of date.", says)
    })?;
    Ok(form)
}

/// To the sign-in, and from there back to a page. What a form wanted is not done afterwards.
fn to_sign_in(uri: &Uri, is_post: bool) -> Response {
    let wish = uri.path_and_query().map_or("/", |path| path.as_str());
    let next = if is_post || wish == "/" { "" } else { wish };
    Redirect::to(&address("/login", &[("next", next)])).into_response()
}

/// Where to go after signing in: a page of this console, or Today. Everything that a browser could read as another website
/// is dropped.
pub(crate) fn return_to(wish: &str) -> &str {
    let is_plain = wish.starts_with('/')
        && !wish.starts_with("//")
        && wish.len() <= 1_000
        && wish.bytes().all(|b| b.is_ascii_graphic() && b != b'\\')
        && !is_open(wish.split(['?', '#']).next().unwrap_or_default());
    if is_plain { wish } else { "/" }
}

/// What every answer gets, whoever made it.
fn finish(ops: &Ops, around: &Around, mut response: Response, uri: &Uri) -> Response {
    if response.status() == StatusCode::UNAUTHORIZED {
        response = to_sign_in(uri, around.form.is_some());
    }
    if response.status().is_client_error() || response.status().is_server_error() {
        response = with_page(ops, around, response);
    }
    let is_page = response.headers().get(CONTENT_TYPE).is_some_and(|kind| kind.as_bytes().starts_with(b"text/html"));
    let headers = response.headers_mut();
    for (name, value) in headers::for_page(headers::Kind::Page, true) {
        headers.insert(name, HeaderValue::from_static(value));
    }
    // An answer that ends the session must not get a new secret for it behind that.
    let ends = headers.get_all(SET_COOKIE).iter().any(|cookie| cookie.as_bytes().starts_with(b"__Host-ops="));
    if let Some(visit) = around.visit.as_ref().filter(|_| !ends) {
        SetCookie::put(&visit.set_cookies, headers);
    }
    if is_page
        && around.flash.is_some()
        && let Ok(clear) = HeaderValue::from_str(&flash::clear())
    {
        headers.append(SET_COOKIE, clear);
    }
    response
}

/// Draws the page of an error. An answer that is a page already, such as a form with its mistakes, stays as it is.
fn with_page(ops: &Ops, around: &Around, response: Response) -> Response {
    let failed = response.extensions().get::<Failed>().cloned();
    if failed.is_none() && response.headers().contains_key(CONTENT_TYPE) {
        return response;
    }
    let status = response.status();
    let failed = failed.unwrap_or_else(|| {
        let says = "The address exists, but not for this kind of request. Nothing was changed.";
        Failed::new(status, "This cannot be asked here.", says)
    });
    if failed.is_broken {
        tracing::error!(id = around.id, "the page with this id says that something is broken");
    }
    let page = desk::frame(ops, around, &failed.head);
    let data = serde_json::json!({
        "head": failed.head, "says": failed.says, "id": failed.is_broken.then_some(&around.id),
    });
    let html = ops.engine().and_then(|engine| engine.page("ops/message.html", &page, data));
    let html = html.unwrap_or_else(|error| {
        tracing::error!(%error, "the page of an error failed");
        format!("{} {}", failed.head, failed.says)
    });
    (failed.status, axum::response::Html(html)).into_response()
}

/// Styles, fonts, the script and the icons. They need no session, because the sign-in has them too.
pub(crate) fn files() -> Router<Arc<Ops>> {
    Router::new()
        .route("/assets/{file}", get(asset))
        .route("/favicon.svg", get(async || icon("image/svg+xml", blance_tiles::mark::favicon().into())))
        .route("/apple-touch-icon.png", get(touch_icon))
}

async fn asset(State(ops): State<Arc<Ops>>, Path(file): Path<String>) -> Response {
    let Some((asset, is_ours)) = ops.assets.find(&format!("/assets/{file}")) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    // Another hash belongs to the other server of a deploy: ours is shown, but not kept under that name.
    let keep = if is_ours { "public, max-age=31536000, immutable" } else { "no-store" };
    ([(CONTENT_TYPE, asset.content_type), (CACHE_CONTROL, keep)], asset.body.clone().into_owned()).into_response()
}

/// Drawn once: a telephone asks for it when the console is put on its first screen.
async fn touch_icon() -> Response {
    static PNG: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    let png = PNG.get_or_init(|| blance_tiles::png::render(&blance_tiles::mark::touch_icon(), 1.0).ok());
    png.clone().map_or_else(|| StatusCode::NOT_FOUND.into_response(), |png| icon("image/png", png))
}

fn icon(kind: &'static str, bytes: Vec<u8>) -> Response {
    ([(CONTENT_TYPE, kind), (CACHE_CONTROL, "public, max-age=86400")], bytes).into_response()
}

/// To another page after an action, with one message there.
pub(crate) fn go(ops: &Ops, to: &str, flash: Option<&Flash>) -> Response {
    let mut response = StatusCode::SEE_OTHER.into_response();
    if let Ok(to) = HeaderValue::from_str(to) {
        response.headers_mut().insert(LOCATION, to);
    }
    let cookie = flash.and_then(|flash| flash::set(&ops.store().vault(), ops.store().now(), flash));
    if let Some(cookie) = cookie.and_then(|cookie| HeaderValue::from_str(&cookie).ok()) {
        response.headers_mut().append(SET_COOKIE, cookie);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobody_is_sent_to_another_website_after_signing_in() {
        for good in ["/", "/money/TU-20261223-AB12CD", "/customers?q=a%26b"] {
            assert_eq!(return_to(good), good);
        }
        for wrong in ["", "//evil.test", "https://evil.test", "/\\evil.test", "/a b", "/login?next=/x", "/setup-2fa"] {
            assert_eq!(return_to(wrong), "/", "{wrong}");
        }
        assert_eq!(return_to(&format!("/{}", "a".repeat(1_000))), "/");
    }
}
