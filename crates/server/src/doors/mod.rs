//! The three doors (70-infra.md, Listeners of core). Each one is bound to its own address, knows its one neighbour and
//! refuses everybody else; what a request says about itself counts only when that neighbour says it (35-security.md 11).
//!
//! ```text
//! :8080  gate      from edge-proxy: `X-Blance-Door` and `Host` decide between the website and the model API
//! :9090  ops       from ops-proxy: the operators' console; from this container: `/readyz` and `/metrics`
//! :9091  internal  from the bot, with its password
//! ```

mod gate;
mod internal;
mod lent;
mod ops;
mod ready;

use std::net::{IpAddr, SocketAddr};
use std::panic::AssertUnwindSafe;

use axum::Router;
use axum::body::Body;
use axum::extract::Request;
use axum::response::{IntoResponse as _, Response};
use futures_util::FutureExt as _;
use http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use tower::ServiceExt as _;

pub use gate::{Gate, public};
pub use internal::internal;
pub use ops::operators;
pub use ready::{Readiness, Ready};

/// Where the doors really are, for tests that ask for any free port.
#[derive(Clone, Copy, Debug)]
pub struct Addresses {
    pub public: SocketAddr,
    pub ops: SocketAddr,
    pub internal: SocketAddr,
}

/// Who may knock: the neighbour, and this container itself. The address of the listener belongs to nobody else in its
/// network, so a connection that comes from it was opened by our own program (`blance-server probe`).
#[derive(Clone, Copy, Debug)]
pub struct Peers {
    pub proxy: IpAddr,
    pub own: IpAddr,
}

/// Who has knocked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Knock {
    Proxy,
    Own,
    Stranger,
}

impl Peers {
    fn who(self, peer: SocketAddr) -> Knock {
        let peer = peer.ip().to_canonical();
        if peer == self.proxy.to_canonical() {
            Knock::Proxy
        } else if peer == self.own.to_canonical() {
            Knock::Own
        } else {
            Knock::Stranger
        }
    }
}

/// Whether the request was sent to this host. Browsers and programs write a name in any case.
fn is_for(headers: &HeaderMap, host: &str) -> bool {
    // Of two hosts the proxy may have read the other one.
    let mut named = headers.get_all(header::HOST).iter();
    let (Some(value), None) = (named.next(), named.next()) else { return false };
    value.as_bytes().eq_ignore_ascii_case(host.as_bytes())
}

/// Lets a router answer. A mistake in a page ends this one request with a 500 and nothing else.
async fn answer(router: &Router, request: Request) -> Response {
    let (request, rest) = lent::lend(request);
    let answer = AssertUnwindSafe(router.clone().oneshot(request)).catch_unwind().await;
    rest.throw_away().await;
    match answer {
        Ok(Ok(response)) => response,
        // The panic hook has written down where.
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        Ok(Err(never)) => match never {},
    }
}

/// Says no without a page: only a program or an attacker sees this.
fn refuse(status: StatusCode, text: &'static str) -> Response {
    let mut response = (status, text).into_response();
    set_if_missing(response.headers_mut(), header::CACHE_CONTROL, "no-store");
    response
}

fn set_if_missing(headers: &mut HeaderMap, name: HeaderName, value: &'static str) {
    if !headers.contains_key(&name) {
        headers.insert(name, HeaderValue::from_static(value));
    }
}

fn json(status: StatusCode, body: &serde_json::Value) -> Response {
    let mut response = Response::new(Body::from(body.to_string()));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
