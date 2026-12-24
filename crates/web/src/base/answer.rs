//! What a handler gives back.

use axum::body::Body;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use blance_accounts::KeyError;
use blance_accounts::people::FormError;
use blance_store::StoreError;
use blance_ui::RenderError;

/// A finished answer. Cookies, security headers and the id of the request are added on the way out.
#[derive(Debug)]
pub struct Answer(Response);

/// What a handler returns. `?` turns the errors of the other crates into the page that fits.
pub type Outcome = Result<Answer, Answer>;

impl Answer {
    /// A status and nothing else. The page for it comes from the crate `site`, which stands around the router.
    pub fn bare(status: StatusCode) -> Self {
        Self(status.into_response())
    }

    /// There is no such thing, or it belongs to somebody else: one answer for both.
    pub fn not_found() -> Self {
        Self::bare(StatusCode::NOT_FOUND)
    }

    /// Whether it is [`Answer::not_found`].
    pub(crate) fn is_missing(&self) -> bool {
        self.0.status() == StatusCode::NOT_FOUND
    }

    /// Something of ours broke. The reason goes to the log only.
    pub fn broken(error: &dyn std::fmt::Display) -> Self {
        tracing::error!(%error, "a page could not be made");
        Self::bare(StatusCode::INTERNAL_SERVER_ERROR)
    }

    /// Too much in too little time.
    pub fn too_many(seconds: u64) -> Self {
        let mut response = StatusCode::TOO_MANY_REQUESTS.into_response();
        response.headers_mut().insert(header::RETRY_AFTER, seconds.max(1).into());
        Self(response)
    }

    /// 303 to a page of ours.
    pub(super) fn see(to: &str) -> Self {
        let Ok(to) = HeaderValue::from_str(to) else { return Self::broken(&"an address with odd characters") };
        let mut response = StatusCode::SEE_OTHER.into_response();
        response.headers_mut().insert(header::LOCATION, to);
        Self(response)
    }

    pub(super) fn html(status: StatusCode, html: String) -> Self {
        let mut response = Response::new(Body::from(html));
        *response.status_mut() = status;
        response.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
        Self(response)
    }

    /// Adds or replaces a header.
    #[must_use]
    pub fn with(mut self, name: header::HeaderName, value: &'static str) -> Self {
        self.0.headers_mut().insert(name, HeaderValue::from_static(value));
        self
    }
}

impl IntoResponse for Answer {
    fn into_response(self) -> Response {
        self.0
    }
}

/// Streams, files and JSON: whatever is not a page.
impl From<Response> for Answer {
    fn from(response: Response) -> Self {
        Self(response)
    }
}

impl From<StoreError> for Answer {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::NotFound(_) => Self::not_found(),
            StoreError::Busy | StoreError::Closed => {
                tracing::warn!(%error, "the database did not answer in time");
                Self::bare(StatusCode::SERVICE_UNAVAILABLE)
            }
            error => Self::broken(&error),
        }
    }
}

/// For errors that a page does not explain itself.
impl From<KeyError> for Answer {
    fn from(error: KeyError) -> Self {
        match error {
            KeyError::NotFound => Self::not_found(),
            KeyError::SignedOut => Self::see("/login?ended=1"),
            KeyError::Wait(wait) => Self::too_many(wait.as_secs()),
            KeyError::Store(error) => error.into(),
            error => Self::broken(&error),
        }
    }
}

impl From<FormError> for Answer {
    fn from(error: FormError) -> Self {
        match error {
            FormError::WrongSource | FormError::WrongToken => Self::bare(StatusCode::FORBIDDEN),
            FormError::TooMany => Self::too_many(60),
        }
    }
}

impl From<RenderError> for Answer {
    fn from(error: RenderError) -> Self {
        Self::broken(&error)
    }
}
