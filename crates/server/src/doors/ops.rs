use std::net::SocketAddr;

use axum::Router;
use axum::extract::{ConnectInfo, Request, State};
use axum::response::{IntoResponse as _, Response};
use blance_common::Origin;
use http::{StatusCode, header};

use super::{Knock, Peers, Ready, answer, is_for, refuse};
use crate::numbers::Numbers;

#[derive(Clone)]
struct Door {
    peers: Peers,
    host: String,
    console: Router,
    ready: Ready,
    numbers: Numbers,
}

/// The router of the operators' listener. `/readyz` and `/metrics` answer only this container: whoever comes through the
/// proxy finds nothing there.
pub fn operators(console: Router, ops: &Origin, peers: Peers, ready: Ready, numbers: Numbers) -> Router {
    let door = Door { peers, host: ops.authority(), console, ready, numbers };
    Router::new().fallback(enter).with_state(door)
}

async fn enter(State(door): State<Door>, ConnectInfo(peer): ConnectInfo<SocketAddr>, request: Request) -> Response {
    let knock = door.peers.who(peer);
    // On a machine for tests both have the same address.
    let is_inside = knock == Knock::Own || (knock == Knock::Proxy && door.peers.own == door.peers.proxy);
    match request.uri().path() {
        "/readyz" if is_inside => door.ready.answer().await,
        "/metrics" if is_inside => {
            let kind = [(header::CONTENT_TYPE, "text/plain; version=0.0.4; charset=utf-8")];
            (kind, door.numbers.text()).into_response()
        }
        "/readyz" | "/metrics" | "/healthz" if knock == Knock::Proxy => StatusCode::NOT_FOUND.into_response(),
        _ if knock != Knock::Proxy => refuse(StatusCode::FORBIDDEN, "This door is not for you."),
        _ if !is_for(request.headers(), &door.host) => {
            refuse(StatusCode::MISDIRECTED_REQUEST, "This server does not answer here.")
        }
        _ => answer(&door.console, request).await,
    }
}
