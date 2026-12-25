//! Answers that core writes itself.

use axum::body::Body;
use blance_common::{Id, Req};
use blance_wire::Dialect;
use blance_wire::error::ApiError;
use bytes::Bytes;
use http::{Response, StatusCode, header};

use crate::headers;

/// A JSON answer.
pub(crate) fn json(status: u16, body: impl Into<Body>) -> Response<Body> {
    let mut answer = Response::new(body.into());
    *answer.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    headers::set(answer.headers_mut(), header::CONTENT_TYPE.as_str(), "application/json");
    headers::set(answer.headers_mut(), header::CACHE_CONTROL.as_str(), "no-store");
    answer
}

/// An error in the language of the client.
pub(crate) fn error(error: &ApiError, dialect: Dialect, id: Id<Req>) -> Response<Body> {
    let mut answer = json(error.status(dialect), error.body(dialect, &id.to_string()));
    headers::about_retry(answer.headers_mut(), error, dialect);
    answer
}

/// What a provider said about a wrong request, already cleaned.
pub(crate) fn passed_on(status: u16, body: Bytes, retry: Option<bool>) -> Response<Body> {
    let mut answer = json(status, body);
    // Sending the same again does not help, whatever the provider forgot to say.
    let retry = retry.unwrap_or(false);
    headers::set(answer.headers_mut(), "x-should-retry", if retry { "true" } else { "false" });
    answer
}
