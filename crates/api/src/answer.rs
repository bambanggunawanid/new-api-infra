//! One form for everything that goes wrong. A handler returns a [`Refusal`]; the outermost layer writes it, because only
//! that one knows the number of the call and in which form this door answers.

use std::time::Duration;

use axum::body::Body;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use blance_accounts::programs::TokenError;
use blance_accounts::{KeyError, StreamError};
use blance_common::{Id, Req};
use blance_shapes::{ApiError, Code, OAuthCode, OAuthError};
use blance_store::StoreError;
use blance_wire::Dialect;
use blance_wire::error::ApiError as ModelError;
use serde::Serialize;

/// What a handler gives.
pub(crate) type Answer = Result<Response, Refusal>;

/// A call that was not done, and for the log why.
#[derive(Clone, Debug)]
pub(crate) struct Refusal {
    pub error: Box<ApiError>,
    /// Only for us. It never leaves the server.
    pub cause: Option<String>,
}

/// In which form a door says that something went wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Form {
    /// `{"error":{"code":…,"message":…},"request_id":…}`
    Account,
    /// `{"error":"invalid_grant","error_description":…}`, as RFC 6749 wants it.
    OAuth,
    /// As the model API does it: whoever asks a model reads errors in that form.
    Model,
}

impl Form {
    pub fn of(path: &str) -> Self {
        if path.starts_with("/oauth/") {
            Self::OAuth
        } else if path.starts_with("/v1/") {
            Self::Model
        } else {
            Self::Account
        }
    }
}

impl Refusal {
    pub fn new(code: Code) -> Self {
        ApiError::new(code).into()
    }

    pub fn with(code: Code, says: impl Into<String>) -> Self {
        ApiError::with(code, says).into()
    }

    /// 400 about one field.
    pub fn field(name: &str, says: impl Into<String>) -> Self {
        ApiError::with(Code::InvalidRequest, says).at(name).into()
    }

    /// There is no such thing in this account. The same for a thing of somebody else.
    pub fn no_such_thing() -> Self {
        Self::with(Code::NotFound, "There is nothing with this id in your account.")
    }

    /// Our own fault.
    pub fn broken(why: &impl ToString) -> Self {
        Self { cause: Some(why.to_string()), ..Self::new(Code::Internal) }
    }

    /// Too often. `wait` is the time until it goes on.
    pub fn too_often(says: &str, wait: Duration) -> Self {
        ApiError::with(Code::RateLimited, says).after(seconds(wait)).into()
    }

    /// Names the page of the website that can do it.
    #[must_use]
    pub fn page(mut self, address: String) -> Self {
        self.error.detail.url = Some(address);
        self
    }

    pub fn after(mut self, wait: Duration) -> Self {
        (self.error.retry_after, self.error.should_retry) = (Some(seconds(wait)), Some(true));
        self
    }

    /// The whole answer.
    pub fn write(&self, form: Form, id: Id<Req>) -> Response {
        let error = &self.error;
        let (status, body) = match form {
            Form::Account => (error.code.info().http, serde_json::to_string(&error.body(Some(id)))),
            Form::OAuth => {
                let (status, name) = match error.code {
                    Code::RateLimited => (429, OAuthCode::SlowDown),
                    Code::Busy | Code::Internal => (503, OAuthCode::SlowDown),
                    code => (code.info().http, OAuthCode::InvalidRequest),
                };
                let body = OAuthError { error: name, error_description: error.message.clone() };
                (status, serde_json::to_string(&body))
            }
            Form::Model => {
                let shown = ModelError { param: error.param.clone(), ..ModelError::new(error.code, &error.message) };
                (shown.status(Dialect::Messages), Ok(shown.body(Dialect::Messages, &id.to_string())))
            }
        };
        let mut answer = Response::new(Body::from(body.unwrap_or_default()));
        *answer.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let headers = answer.headers_mut();
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
        if let Some(wait) = error.retry_after {
            headers.insert(header::RETRY_AFTER, wait.into());
        }
        if let Some(again) = error.should_retry {
            headers.insert("x-should-retry", HeaderValue::from_static(if again { "true" } else { "false" }));
        }
        if status == 401 && form == Form::Account {
            headers.insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }
        answer
    }
}

fn seconds(wait: Duration) -> u32 {
    u32::try_from(wait.as_millis().div_ceil(1_000)).unwrap_or(u32::MAX).max(1)
}

/// Goes to the outermost layer, which writes it.
impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let mut answer = StatusCode::INTERNAL_SERVER_ERROR.into_response();
        answer.extensions_mut().insert(self);
        answer
    }
}

impl From<ApiError> for Refusal {
    fn from(error: ApiError) -> Self {
        Self { error: Box::new(error), cause: None }
    }
}

impl From<StoreError> for Refusal {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::NotFound(_) => Self::no_such_thing(),
            StoreError::Busy | StoreError::Closed => Self::new(Code::Busy).after(Duration::from_secs(1)),
            other => Self::broken(&other),
        }
    }
}

impl From<TokenError> for Refusal {
    fn from(error: TokenError) -> Self {
        match error {
            TokenError::Store(error) => error.into(),
            other => Self::with(other.code(), other.to_string()),
        }
    }
}

impl From<StreamError> for Refusal {
    fn from(error: StreamError) -> Self {
        match error {
            StreamError::Store(error) => error.into(),
            // A connection that broke is noticed after a while: then there is room again.
            StreamError::Full(says) => Self::too_often(says, Duration::from_secs(15)),
        }
    }
}

impl From<KeyError> for Refusal {
    fn from(error: KeyError) -> Self {
        let (code, says) = (error.code(), error.to_string());
        match error {
            KeyError::Store(error) => error.into(),
            KeyError::Wait(wait) => Self::with(code, says).after(wait),
            KeyError::Wrong(fields) => match fields.first() {
                Some(field) => Self::field(name_here(field.name), says),
                None => Self::with(code, says),
            },
            _ => Self::with(code, says),
        }
    }
}

/// The accounts name a field as the form of the website does.
fn name_here(field: &'static str) -> &'static str {
    if field == "cap" { "cap_idr_micro" } else { field }
}

/// 200 with this as JSON.
pub(crate) fn json(value: &impl Serialize) -> Answer {
    let body = serde_json::to_vec(value).map_err(|error| Refusal::broken(&error))?;
    Ok(([(header::CONTENT_TYPE, HeaderValue::from_static("application/json"))], body).into_response())
}

/// 204
pub(crate) fn nothing() -> Answer {
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_waiting_time_is_never_told_too_short() {
        assert_eq!([0, 1, 1_000, 1_001].map(|ms| seconds(Duration::from_millis(ms))), [1, 1, 1, 2]);
    }

    #[test]
    fn what_goes_wrong_inside_goes_to_the_log_and_not_to_the_caller() {
        let refusal = Refusal::from(StoreError::Unreadable("api_keys.models".to_owned()));
        assert!(refusal.cause.as_ref().unwrap().contains("api_keys"));
        for form in [Form::Account, Form::OAuth, Form::Model] {
            assert!(!refusal.error.message.contains("api_keys"), "{form:?}");
        }
        assert_eq!(Refusal::from(StoreError::Closed).error.retry_after, Some(1));
        assert_eq!(Refusal::from(KeyError::Wait(Duration::from_secs(90))).error.retry_after, Some(90));
    }
}
