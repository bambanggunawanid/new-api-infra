//! What went wrong, as a page. A handler returns a [`Fault`]; the door draws the page around it.

use axum::response::{IntoResponse, Response};
use blance_accounts::OpsError;
use blance_pay::PayError;
use blance_shapes::Code;
use blance_store::StoreError;
use blance_ui::RenderError;
use http::StatusCode;

/// Why a page or an action did not come about.
#[derive(Debug, thiserror::Error)]
pub(crate) enum Fault {
    #[error("not found")]
    NotFound,
    #[error(transparent)]
    Ops(#[from] OpsError),
    #[error(transparent)]
    Pay(#[from] PayError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Render(#[from] RenderError),
}

/// A failed answer without its page. The door finds it in the extensions of the response.
#[derive(Clone, Debug)]
pub(crate) struct Failed {
    pub status: StatusCode,
    pub head: String,
    pub says: String,
    /// Something is broken, and not only refused: the log has the reason under the id of the request.
    pub is_broken: bool,
}

impl Failed {
    pub fn new(status: StatusCode, head: &str, says: &str) -> Self {
        Self { status, head: head.to_owned(), says: says.to_owned(), is_broken: false }
    }

    pub fn missing() -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "This page does not exist.",
            "The address may be mistyped, or what it named is gone. Nothing was changed.",
        )
    }

    fn broken(cause: &dyn std::error::Error) -> Self {
        tracing::error!(error = %cause, "a page of the operators failed");
        Self {
            is_broken: true,
            ..Self::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "This did not work.",
                "The fault is ours, and the log says why. Nothing was changed. Load the page again in a moment.",
            )
        }
    }
}

impl From<&Fault> for Failed {
    fn from(fault: &Fault) -> Self {
        let refused = |status, says: &dyn std::fmt::Display| Self::new(status, "This was not done.", &says.to_string());
        match fault {
            Fault::NotFound
            | Fault::Ops(OpsError::NotFound(_) | OpsError::Store(StoreError::NotFound(_)))
            | Fault::Store(StoreError::NotFound(_))
            | Fault::Pay(PayError::NotFound) => Self::missing(),
            Fault::Ops(OpsError::Store(error)) | Fault::Store(error) => Self::broken(error),
            Fault::Render(error) => Self::broken(error),
            Fault::Pay(error @ (PayError::Busy | PayError::Internal)) => Self::broken(error),
            Fault::Ops(error @ OpsError::OwnerOnly) => {
                Self::new(StatusCode::FORBIDDEN, "Only an owner can do this.", &format!("{error} Ask one of them."))
            }
            Fault::Ops(error @ OpsError::Changed) => refused(StatusCode::CONFLICT, error),
            Fault::Ops(error) => refused(StatusCode::UNPROCESSABLE_ENTITY, error),
            Fault::Pay(error) => {
                let status = match error.code() {
                    Code::OwnerRequired => StatusCode::FORBIDDEN,
                    Code::OrderChanged => StatusCode::CONFLICT,
                    _ => StatusCode::UNPROCESSABLE_ENTITY,
                };
                refused(status, error)
            }
        }
    }
}

impl IntoResponse for Fault {
    fn into_response(self) -> Response {
        // The session ended while the page was being made: the door sends them to the sign-in.
        let failed = if matches!(self, Self::Ops(OpsError::SignedOut)) {
            Failed::new(StatusCode::UNAUTHORIZED, "", "")
        } else {
            Failed::from(&self)
        };
        failed.into_response()
    }
}

impl IntoResponse for Failed {
    fn into_response(self) -> Response {
        let mut response = self.status.into_response();
        response.extensions_mut().insert(self);
        response
    }
}
