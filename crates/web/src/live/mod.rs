//! Live updates of open pages: `/app/live` sends what changed as finished parts of the page, each with the id of what it
//! replaces (50-web.md 0.6). The names of the events are those of `/api/v1/live`.
//!
//! ```text
//! bus of the store ─► stream ─► board (what this page has been told) ─► at most four times a second: parts as HTML
//!                       │
//!                       └─ every second while something runs: the database, because another server may answer it
//! ```

mod board;
mod stream;

use axum::body::Body;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use blance_accounts::StreamError;
use blance_common::Ms;
use blance_store::StoreError;
use serde::Deserialize;

use crate::base::{Answer, Asks, Console, Front, Outcome, Pages, Who};
pub use stream::Pace;
use stream::Stream;

pub(crate) fn pages() -> Pages {
    pages_at("/app/live", Pace::default())
}

/// The same with other times, for tests that cannot wait for them.
pub fn pages_at(path: &'static str, pace: Pace) -> Pages {
    Pages::new().get(path, move |front: Front, asked: Asks<Asked>| live(front, asked, pace))
}

/// How much of a page the live updates know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum View {
    /// Its rows and amounts, one by one.
    Parts,
    /// Only the balance. The rest is loaded again from time to time while requests come in.
    Whole,
}

/// What `/app/live` was asked for.
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Asked {
    view: String,
    /// When the page was made.
    from: String,
}

/// How long a change may take from its time to its commit.
const COMMIT: i64 = 50;

/// The address of the live updates. Ask for it before reading what the page shows: whatever changes from then on is told.
pub(crate) fn address(front: &Front, view: View) -> String {
    let view = if view == View::Parts { "parts" } else { "whole" };
    format!("/app/live?view={view}&from={}", front.web().store.now().get() - COMMIT)
}

async fn live(front: Front, Asks(asked): Asks<Asked>, pace: Pace) -> Outcome {
    // A script cannot follow anybody to the sign-in page.
    let who = Console::enter(front.clone()).await.map_err(|_| Answer::bare(StatusCode::UNAUTHORIZED))?;
    let (accounts, session) = (&front.web().accounts, who.visit.session.as_str().to_owned());
    let seat = match accounts.open_stream(who.customer(), session).await {
        Ok(seat) => seat,
        Err(StreamError::Full(_)) => return Err(Answer::too_many(15)),
        Err(StreamError::Store(StoreError::Closed)) => return Ok(elsewhere().into()),
        Err(StreamError::Store(error)) => return Err(error.into()),
    };
    // The session was good a moment ago. From now on a signal says when it ends, so nothing is missed in between.
    if !accounts.is_signed_in(&who.visit).await.unwrap_or(true) {
        return Err(Answer::bare(StatusCode::UNAUTHORIZED));
    }
    let view = if asked.view == "whole" { View::Whole } else { View::Parts };
    let last = front.headers().get("last-event-id").and_then(|id| id.to_str().ok()?.parse().ok());
    // A time that has not been yet, or none at all, is nobody's: then the page is as new as the stream.
    let now = front.web().store.now().get();
    let from = last.or_else(|| asked.from.parse().ok()).filter(|from| (0..=now).contains(from)).map(Ms::new);
    let stream = match Stream::open(who, view, from, seat, pace).await {
        Ok(stream) => stream,
        Err(StoreError::Closed) => return Ok(elsewhere().into()),
        Err(error) => return Err(error.into()),
    };
    Ok(events(Body::from_stream(stream.chunks())).into())
}

/// The other server has the streams now. For a minute after a deploy the tunnel still has connections that lead here, so a
/// page can come back to this one. A refusal would end its live updates for many seconds, because a browser gives up after
/// one; so it hears that it should look again, and comes back.
fn elsewhere() -> Response {
    events(Body::from("retry: 2000\nevent: resync\ndata:\n\n"))
}

fn events(body: Body) -> Response {
    let mut response = Response::new(body);
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/event-stream; charset=utf-8"));
    // Nothing on the way may collect the parts.
    headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
    response
}
