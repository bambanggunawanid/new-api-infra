//! What stands in front of the server on the real machine: nginx, with the headers of `deploy/compose/edge`. The website is
//! `http://localhost:<port>`, the model API `http://127.0.0.1:<port>`: a browser takes our cookies on both without TLS.

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::response::{IntoResponse as _, Response};
use blance_testkit::{Server, serve};
use http::{HeaderMap, HeaderName, HeaderValue, StatusCode, Uri, header};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;

/// Who a visitor is unless a request says something else with `x-test-ip` and `x-test-country`.
const IP: &str = "203.0.113.7";
const COUNTRY: &str = "ID";

/// A proxy for one listener of the server. It can point to another server while requests run, as in a deploy.
pub struct Edge {
    server: Server,
    to: Arc<Mutex<Option<u16>>>,
}

#[derive(Clone)]
struct Way {
    to: Arc<Mutex<Option<u16>>>,
    client: Client<HttpConnector, Body>,
    is_for_operators: bool,
}

impl Edge {
    pub(crate) async fn start(is_for_operators: bool) -> Self {
        let to = Arc::<Mutex<Option<u16>>>::default();
        let client = Client::builder(TokioExecutor::new()).build(HttpConnector::new());
        let way = Way { to: to.clone(), client, is_for_operators };
        Self { server: serve(Router::new().fallback(pass).with_state(way)).await, to }
    }

    pub fn port(&self) -> u16 {
        self.server.port()
    }

    /// Requests go to this port from now on. `None`: nobody is there, and the edge says so.
    pub fn point_to(&self, port: Option<u16>) {
        *self.to.lock().unwrap() = port;
    }
}

async fn pass(State(way): State<Way>, mut request: Request) -> Response {
    let port = *way.to.lock().unwrap();
    let Some(port) = port else { return away() };
    let path = request.uri().path_and_query().map_or("/", |path| path.as_str());
    *request.uri_mut() = Uri::try_from(format!("http://127.0.0.1:{port}{path}")).unwrap();
    let headers = request.headers_mut();
    if way.is_for_operators {
        as_operator(headers);
    } else {
        as_visitor(headers);
    }
    match way.client.request(request).await {
        Ok(response) => response.map(Body::new).into_response(),
        Err(_) => away(),
    }
}

fn away() -> Response {
    (StatusCode::SERVICE_UNAVAILABLE, [("x-from", "edge")], "The edge has no server.").into_response()
}

fn as_visitor(headers: &mut HeaderMap) {
    let host = headers.get(header::HOST).and_then(|host| host.to_str().ok()).unwrap_or_default();
    let door = if host.starts_with("localhost") { "web" } else { "api" };
    let ip = headers.remove("x-test-ip").unwrap_or(HeaderValue::from_static(IP));
    let country = headers.remove("x-test-country").unwrap_or(HeaderValue::from_static(COUNTRY));
    for name in ["cf-connecting-ip", "x-forwarded-for", "forwarded", "tailscale-user-login", "x-blance-telegram-user"] {
        headers.remove(HeaderName::from_static(name));
    }
    headers.insert("x-blance-door", HeaderValue::from_static(door));
    headers.insert("x-real-ip", ip);
    headers.insert("cf-ipcountry", country);
}

fn as_operator(headers: &mut HeaderMap) {
    headers.remove("x-real-ip");
    let ip = headers.remove("x-test-ip").unwrap_or(HeaderValue::from_static("100.64.0.9"));
    headers.insert("x-forwarded-for", ip);
    headers.insert("tailscale-user-login", HeaderValue::from_static("owner@example.com"));
}
