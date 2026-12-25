//! The three addresses that payment providers call (PAR-228). They read no cookies and trust nothing but signatures.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Path, Request, State};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use blance_store::names::PayProvider;
use http::{StatusCode, header};
use http_body_util::{BodyExt as _, LengthLimitError, Limited};

use crate::{CallbackAnswer, Pay};

/// The largest message a provider sends is a few KB.
const MOST_BODY: usize = 64 * 1024;
const MOST_TIME: Duration = Duration::from_secs(10);

/// `POST /api/pay/webhook/{tripay,duitku,oxapay}`
pub fn routes(pay: Arc<Pay>) -> Router {
    Router::new().route("/api/pay/webhook/{provider}", post(webhook)).layer(DefaultBodyLimit::disable()).with_state(pay)
}

async fn webhook(State(pay): State<Arc<Pay>>, Path(provider): Path<String>, request: Request) -> Response {
    let provider = PayProvider::parse(&provider).filter(|p| pay.adapter(*p).is_some());
    let Some(provider) = provider else { return (StatusCode::NOT_FOUND, "Not found").into_response() };
    let (parts, body) = request.into_parts();
    let body = match tokio::time::timeout(MOST_TIME, Limited::new(body, MOST_BODY).collect()).await {
        Ok(Ok(body)) => body.to_bytes(),
        Ok(Err(error)) if error.downcast_ref::<LengthLimitError>().is_some() => {
            return (StatusCode::PAYLOAD_TOO_LARGE, "Too large").into_response();
        }
        Ok(Err(_)) => return (StatusCode::BAD_REQUEST, "Not readable").into_response(),
        Err(_) => return (StatusCode::REQUEST_TIMEOUT, "Too slow").into_response(),
    };
    pay.callback(provider, &parts.headers, body).await.into_response()
}

impl IntoResponse for CallbackAnswer {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::OK);
        let headers = [(header::CONTENT_TYPE, self.content_type), (header::CACHE_CONTROL, "no-store")];
        (status, headers, Body::from(self.body)).into_response()
    }
}
