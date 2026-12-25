//! The server's internal listener: the bot's real door, with what can go wrong in front of it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use blance_api::Api;
use blance_shapes::Ready;
use serde_json::json;

pub const TOKEN: &str = "0123456789abcdef0123456789abcdef";

/// One of the two servers. Both have the same database.
pub struct Listener {
    pub api: Arc<Api>,
    /// Whether this server has the jobs.
    pub active: AtomicBool,
    /// So many confirmations of notices get lost.
    pub lost_acks: AtomicUsize,
}

impl Listener {
    pub fn routes(self: Arc<Self>) -> Router {
        blance_api::internal(self.api.clone()).layer(from_fn_with_state(self, before))
    }
}

/// A server without the jobs answers one question and refuses the others.
async fn before(State(server): State<Arc<Listener>>, request: Request, next: Next) -> Response {
    let (path, is_active) = (request.uri().path(), server.active.load(Ordering::SeqCst));
    if path == "/internal/ready" && !is_active {
        return Json(Ready { active: false }).into_response();
    }
    let no = |status: StatusCode, code: &str| {
        (status, Json(json!({"error": {"code": code, "message": "No."}, "request_id": "req_0a1B2c3D4e5F6g7H"})))
            .into_response()
    };
    if !is_active {
        return no(StatusCode::SERVICE_UNAVAILABLE, "busy");
    }
    if path == "/internal/telegram/outbox/ack" {
        let lost = server.lost_acks.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| left.checked_sub(1));
        if lost.is_ok() {
            return no(StatusCode::INTERNAL_SERVER_ERROR, "internal_error");
        }
    }
    let is_long = path == "/internal/telegram/outbox";
    let gives_up = async {
        while !is_long || server.active.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::select! {
        answer = next.run(request) => answer,
        () = gives_up => no(StatusCode::SERVICE_UNAVAILABLE, "busy"),
    }
}
