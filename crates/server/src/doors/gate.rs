use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::extract::{ConnectInfo, Request, State};
use axum::response::{IntoResponse as _, Response};
use axum::routing::any;
use blance_common::{Network, Origin};
use http::{HeaderMap, HeaderName, Method, StatusCode, header};
use serde_json::json;
use tower_http::compression::CompressionLayer;
use tower_http::compression::predicate::{NotForContentType, Predicate as _, SizeAbove};

use super::{Knock, Peers, answer, is_for, json, refuse, set_if_missing};
use crate::House;

/// The customers' listener: one port, two hosts.
#[derive(Clone)]
pub struct Gate {
    peers: Peers,
    website: Side,
    api: Side,
}

/// One of the two hosts.
#[derive(Clone)]
struct Side {
    /// What `X-Blance-Door` calls it.
    door: &'static str,
    host: Arc<str>,
    router: Router,
}

/// Written by the edge for itself or by nobody. They are taken off, so that no code below can believe them by mistake.
const NOT_FOR_US: &[&str] =
    &["x-blance-telegram-user", "x-forwarded-for", "x-forwarded-host", "x-forwarded-proto", "forwarded", "x-real-ip"];

/// The router of the customers' listener.
pub fn public(house: &House, site: &Origin, api: &Origin, peers: Peers) -> Router {
    let website = compressed(house.website()).merge(wrong_host(api));
    let gate = Gate {
        peers,
        website: Side {
            door: "web",
            host: site.authority().into(),
            router: blance_site::with_error_pages(website, house.site.clone()),
        },
        api: Side { door: "api", host: api.authority().into(), router: house.api() },
    };
    Router::new().fallback(enter).with_state(gate)
}

/// Large files become a quarter as large on their way through the tunnel. Streams must not wait for more text, and a page
/// that repeats what somebody typed beside a secret token must not be compressed at all, so only files are.
fn compressed(website: Router) -> Router {
    let files = SizeAbove::new(1024)
        .and(NotForContentType::new("text/event-stream"))
        .and(NotForContentType::new("text/html"))
        .and(NotForContentType::new("application/json"))
        .and(NotForContentType::new("font/"))
        .and(NotForContentType::new("image/png"))
        .and(NotForContentType::new("application/zip"))
        .and(NotForContentType::new("application/octet-stream"));
    website.layer(CompressionLayer::new().gzip(true).compress_when(files))
}

/// `/v1/…` on the website: the base address of somebody's program is wrong, and the answer says the right one.
fn wrong_host(api: &Origin) -> Router {
    let text = format!("The API is at {}/v1. This is the address of the website.", api);
    let hint = move || {
        let text = text.clone();
        async move {
            let error =
                json!({"type": "not_found_error", "message": text, "code": "endpoint_not_offered", "param": null});
            json(StatusCode::NOT_FOUND, &json!({"type": "error", "error": error}))
        }
    };
    Router::new().route("/v1/{*rest}", any(hint))
}

async fn enter(State(gate): State<Gate>, ConnectInfo(peer): ConnectInfo<SocketAddr>, mut request: Request) -> Response {
    // For a monitor outside: is somebody there at all? It learns nothing and costs nothing.
    if request.uri().path() == "/healthz" && (request.method() == Method::GET || request.method() == Method::HEAD) {
        return refuse(StatusCode::OK, "ok");
    }
    let Some((side, network)) = gate.side(peer, request.headers()) else {
        return refuse(StatusCode::MISDIRECTED_REQUEST, "This server does not answer here.");
    };
    for name in NOT_FOR_US {
        request.headers_mut().remove(HeaderName::from_static(name));
    }
    request.extensions_mut().insert(network);
    let mut response = answer(&side.router, request).await;
    if side.door == "api" && is_bare_failure(&response) {
        response = our_mistake();
    }
    set_if_missing(response.headers_mut(), header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    set_if_missing(response.headers_mut(), header::STRICT_TRANSPORT_SECURITY, "max-age=31536000");
    response
}

impl Gate {
    /// Which host is meant, and who asks. `None`: not from our proxy, or for a host that is not ours.
    fn side(&self, peer: SocketAddr, headers: &HeaderMap) -> Option<(&Side, Network)> {
        if self.peers.who(peer) == Knock::Stranger {
            return None;
        }
        let sides = [&self.website, &self.api];
        let is_meant = |side: &&&Side| is_for(headers, &side.host);
        let door = headers.get("x-blance-door").and_then(|door| door.to_str().ok());
        #[cfg(feature = "testing")]
        if door.is_none() && peer.ip().is_loopback() {
            // Tests may leave the edge out. Then the caller is this machine.
            let side = *sides.iter().find(is_meant)?;
            let agent = headers.get(header::USER_AGENT).and_then(|agent| agent.to_str().ok()).unwrap_or_default();
            return Some((side, Network { ip: peer.ip(), user_agent: agent.to_owned(), ..Network::local() }));
        }
        let side = *sides.iter().filter(|side| Some(side.door) == door).find(is_meant)?;
        let network = Network::from_proxy(headers, peer.ip(), peer.ip()).ok()?;
        Some((side, network))
    }
}

/// The model API always answers with JSON of its own. A status without anything is a mistake in the program.
fn is_bare_failure(response: &Response) -> bool {
    response.status().is_server_error() && !response.headers().contains_key(header::CONTENT_TYPE)
}

fn our_mistake() -> Response {
    let text = "Something went wrong on our side. The request was not charged. Try again.";
    let error = json!({"type": "api_error", "message": text, "code": "internal_error", "param": null});
    let body = json!({"type": "error", "error": error});
    json(StatusCode::INTERNAL_SERVER_ERROR, &body).into_response()
}
