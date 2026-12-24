//! The pages for what went wrong: what happened, what happened to the money, what to do. They need no session and no
//! database, so they also work while something is broken. Every door of the website can use them.

use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use blance_markdown::to_html;
use blance_ui::ThemeChoice;
use serde::Serialize;

use crate::site::{Site, html_response};
use crate::texts::{self, engine, fill};
use crate::visitor;

/// One kind of trouble with a page of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// 403: the token of a form does not fit.
    OldForm,
    NotFound,
    /// 404: the text exists, but the owner has not published it.
    NotYet,
    Method,
    /// 408: only a part of a form arrived.
    TooSlow,
    TooLarge,
    TooMany,
    Broken,
    Away,
}

impl Trouble {
    pub const ALL: [Self; 9] = [
        Self::OldForm,
        Self::NotFound,
        Self::NotYet,
        Self::Method,
        Self::TooSlow,
        Self::TooLarge,
        Self::TooMany,
        Self::Broken,
        Self::Away,
    ];

    /// The trouble behind a status, when it has a page.
    pub const fn of(status: StatusCode) -> Option<Self> {
        Some(match status.as_u16() {
            403 => Self::OldForm,
            404 => Self::NotFound,
            405 => Self::Method,
            408 => Self::TooSlow,
            413 => Self::TooLarge,
            429 => Self::TooMany,
            500 => Self::Broken,
            503 => Self::Away,
            _ => return None,
        })
    }

    pub const fn status(self) -> StatusCode {
        match self {
            Self::OldForm => StatusCode::FORBIDDEN,
            Self::NotFound | Self::NotYet => StatusCode::NOT_FOUND,
            Self::Method => StatusCode::METHOD_NOT_ALLOWED,
            Self::TooSlow => StatusCode::REQUEST_TIMEOUT,
            Self::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            Self::TooMany => StatusCode::TOO_MANY_REQUESTS,
            Self::Broken => StatusCode::INTERNAL_SERVER_ERROR,
            Self::Away => StatusCode::SERVICE_UNAVAILABLE,
        }
    }

    const fn file(self) -> (&'static str, &'static str) {
        match self {
            Self::OldForm => ("403", include_str!("../content/errors/403.md")),
            Self::NotFound => ("404", include_str!("../content/errors/404.md")),
            Self::NotYet => ("not-yet", include_str!("../content/errors/not-yet.md")),
            Self::Method => ("405", include_str!("../content/errors/405.md")),
            Self::TooSlow => ("408", include_str!("../content/errors/408.md")),
            Self::TooLarge => ("413", include_str!("../content/errors/413.md")),
            Self::TooMany => ("429", include_str!("../content/errors/429.md")),
            Self::Broken => ("500", include_str!("../content/errors/500.md")),
            Self::Away => ("503", include_str!("../content/errors/503.md")),
        }
    }

    /// Whether the same address can work in a moment.
    const fn can_repeat(self) -> bool {
        matches!(self, Self::TooMany | Self::Broken | Self::Away)
    }
}

/// What is known about the request that ended in trouble.
#[derive(Clone, Copy, Debug, Default)]
pub struct Around<'a> {
    pub theme: Option<ThemeChoice>,
    /// Only chooses the way out that is offered.
    pub signed_in: bool,
    pub request_id: Option<&'a str>,
    /// The path that was asked for, for "Try again".
    pub again: Option<&'a str>,
}

#[derive(Serialize)]
struct Words<'a> {
    support: &'a str,
}

#[derive(Serialize)]
struct Shown<'a> {
    html: String,
    signed_in: bool,
    again: Option<&'a str>,
    request_id: Option<&'a str>,
    /// Somebody looked for something: the ways to other pages stand in the header.
    is_missing: bool,
    /// What they looked for in the documentation, for its search field.
    q: Option<String>,
}

/// The last part of an address of the documentation, in words.
fn looked_for(path: &str) -> Option<String> {
    let rest = path.split(['?', '#']).next()?.strip_prefix("/docs/")?;
    let last = rest.trim_end_matches('/').rsplit('/').next()?;
    let last = last.trim_end_matches(".md").trim_end_matches(".html");
    let words: String =
        last.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { ' ' }).take(60).collect();
    Some(words.split_whitespace().collect::<Vec<_>>().join(" "))
}

impl Site {
    /// The page for some trouble.
    pub fn trouble(&self, what: Trouble, around: Around<'_>) -> Response {
        match self.trouble_html(what, around) {
            Some(html) => html_response(what.status(), html),
            // The page for trouble is in trouble itself.
            None => (what.status(), "Something went wrong on our side. Try again in a few minutes.").into_response(),
        }
    }

    fn trouble_html(&self, what: Trouble, around: Around<'_>) -> Option<String> {
        let (name, file) = what.file();
        let settings = self.store.settings();
        let made = texts::open(name, file).and_then(|(head, body)| {
            let words = Words { support: &settings.brand.support_email };
            Ok((head, fill(&engine(), name, body, words)?))
        });
        let (head, text) = made.inspect_err(|error| tracing::error!(%error, "an error page has a wrong text")).ok()?;
        let mut page = self.blank(around.theme);
        page.title = head.title;
        let shown = Shown {
            html: to_html(&texts::read(&text)),
            signed_in: around.signed_in,
            again: around.again.filter(|path| what.can_repeat() && is_own_path(path)),
            request_id: around.request_id,
            is_missing: matches!(what, Trouble::NotFound | Trouble::NotYet),
            q: around.again.filter(|_| what == Trouble::NotFound).and_then(looked_for),
        };
        let html = self.engine().ok()?.page("site/error.html", &page, shown);
        html.inspect_err(|error| tracing::error!(%error, "an error page could not be made")).ok()
    }
}

/// A path of ours. Browsers read a backslash as a slash, so `/\\host` would lead away like `//host`.
fn is_own_path(path: &str) -> bool {
    path.starts_with('/') && !path.starts_with("//") && !path.contains('\\')
}

/// Puts the error pages around the finished router of a door: for addresses that do not exist, for wrong methods, and in
/// place of a bare status with which a handler ended. Answers with a content of their own stay as they are, and so does
/// everything for programs.
pub fn with_error_pages(router: Router, site: Arc<Site>) -> Router {
    let nothing = || async { StatusCode::NOT_FOUND };
    router.fallback(nothing).layer(from_fn_with_state(site, explain))
}

async fn explain(State(site): State<Arc<Site>>, request: Request, next: Next) -> Response {
    let headers = request.headers().clone();
    let again = request.uri().path_and_query().map(ToString::to_string).unwrap_or_default();
    let is_for_programs = request.uri().path().starts_with("/api/") || request.uri().path().starts_with("/oauth/");
    let response = next.run(request).await;
    // axum's own refusals are a status with a line of plain text or with nothing.
    let kind = response.headers().get(header::CONTENT_TYPE);
    let is_bare = kind.is_none_or(|kind| kind.as_bytes().starts_with(b"text/plain"));
    if is_for_programs || !is_bare || !(response.status().is_client_error() || response.status().is_server_error()) {
        return response;
    }
    let id = response.headers().get("x-request-id").or(headers.get("x-request-id"));
    let id = id.and_then(|id| id.to_str().ok()).filter(|id| id.len() <= 64).map(str::to_owned);
    let Some(what) = Trouble::of(response.status()) else { return response };
    let around = Around {
        theme: visitor::theme(&headers),
        signed_in: visitor::has_session_cookie(&headers),
        request_id: id.as_deref(),
        again: Some(&again),
    };
    let mut page = site.trouble(what, around);
    // What the first answer said beside its text still holds: cookies, how long to wait, which methods there are.
    for (name, value) in response.headers() {
        if ![header::CONTENT_TYPE, header::CONTENT_LENGTH].contains(name) && !page.headers().contains_key(name) {
            page.headers_mut().append(name, value.clone());
        }
    }
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn try_again_never_leads_away() {
        assert!(is_own_path("/docs/?q=a"));
        assert!(!is_own_path("//evil.example") && !is_own_path("/\\evil.example") && !is_own_path(""));
    }

    #[test]
    fn a_missing_page_of_the_docs_says_what_was_looked_for() {
        assert_eq!(looked_for("/docs/rate-limits.md?lang=curl").as_deref(), Some("rate limits"));
        assert_eq!(looked_for("/docs/a/b%22%3E/").as_deref(), Some("b 22 3E"));
        assert_eq!(looked_for("/nothing"), None);
    }

    #[test]
    fn every_status_with_a_page_leads_to_it() {
        for what in Trouble::ALL {
            let found = Trouble::of(what.status()).unwrap();
            assert!(found == what || (what, found) == (Trouble::NotYet, Trouble::NotFound));
            let (name, file) = what.file();
            assert!(texts::open(name, file).is_ok());
        }
        assert_eq!(Trouble::of(StatusCode::IM_A_TEAPOT), None);
    }
}
