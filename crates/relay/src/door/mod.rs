//! The API door: which path asks for what (20-relay.md 5.2, PAR-246 to PAR-257). Two mistakes in the base address are so common that they are
//! simply understood: `/v1` twice, and none at all.

pub(crate) mod answers;
mod count;
mod models;

use std::net::IpAddr;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use blance_accounts::read_api_key;
use blance_common::{Id, Network, Req};
use blance_shapes::Code;
use blance_wire::error::ApiError;
use blance_wire::{Dialect, Endpoint};
use http::{HeaderMap, Method, Request, Response, StatusCode, header};
use percent_encoding::percent_decode_str;

use crate::admit::Known;
use crate::flow::{Login, Visit};
use crate::headers;
use crate::relay::Relay;
use crate::words::Deny;

/// What a path asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    /// A model works.
    Generate(Endpoint),
    CountTokens,
    Models,
    Model(String),
    /// Coding tools open their connection with this.
    Hello,
}

impl Target {
    fn of(path: &str) -> Option<Self> {
        if path == "/api/hello" {
            return Some(Self::Hello);
        }
        let once = path.strip_prefix("/v1");
        let rest = once.map_or(path, |rest| rest.strip_prefix("/v1").unwrap_or(rest));
        Some(match rest {
            "/messages" if once.is_some() => Self::Generate(Endpoint::Messages),
            "/messages/count_tokens" if once.is_some() => Self::CountTokens,
            "/chat/completions" => Self::Generate(Endpoint::Chat),
            "/responses" => Self::Generate(Endpoint::Responses),
            "/embeddings" => Self::Generate(Endpoint::Embeddings),
            "/models" => Self::Models,
            _ => {
                let id = rest.strip_prefix("/models/").filter(|id| !id.is_empty())?;
                Self::Model(percent_decode_str(id).decode_utf8_lossy().into_owned())
            }
        })
    }

    fn allows(&self, method: &Method) -> bool {
        match self {
            Self::Generate(_) | Self::CountTokens => method == Method::POST,
            Self::Models | Self::Model(_) | Self::Hello => method == Method::GET || method == Method::HEAD,
        }
    }

    const fn methods(&self) -> &'static str {
        match self {
            Self::Generate(_) | Self::CountTokens => "POST, OPTIONS",
            Self::Models | Self::Model(_) | Self::Hello => "GET, HEAD, OPTIONS",
        }
    }
}

/// Every path of the API door, unknown ones included. The server puts the [`Network`] of the caller into the extensions of
/// the request; without it the caller has no country and is only served where there is no rule.
pub fn routes(relay: Arc<Relay>) -> Router {
    Router::new().fallback(answer).with_state(relay)
}

async fn answer(State(relay): State<Arc<Relay>>, request: Request<Body>) -> Response<Body> {
    let id = Id::random();
    let mut answer = Box::pin(relay.at_the_door(id, request)).await;
    headers::everywhere(answer.headers_mut(), id);
    answer
}

impl Relay {
    async fn at_the_door(self: Arc<Self>, id: Id<Req>, request: Request<Body>) -> Response<Body> {
        let began = self.timer.now();
        let (head, body) = request.into_parts();
        if head.method == Method::OPTIONS {
            return preflight();
        }
        let path = head.uri.path();
        let dialect = Dialect::of(path, head.headers.contains_key("anthropic-version"));
        let Some(target) = Target::of(path) else {
            let text = "There is nothing at this address. The documentation lists the endpoints.";
            let code = if path.starts_with("/v1/") { Code::EndpointNotOffered } else { Code::NotFound };
            return answers::error(&ApiError::new(code, text), dialect, id);
        };
        if !target.allows(&head.method) {
            let mut answer = answers::error(&Deny::plain(Code::MethodNotAllowed).error, dialect, id);
            headers::set(answer.headers_mut(), header::ALLOW.as_str(), target.methods());
            return answer;
        }
        let network = head.extensions.get::<Network>().cloned().unwrap_or_else(Network::local);
        let visit = Visit {
            id,
            endpoint: if let Target::Generate(endpoint) = target { endpoint } else { Endpoint::CountTokens },
            dialect,
            began,
            login: match read_api_key(&head.headers) {
                Ok(key) => Login::Known(Known::Secret(key)),
                Err(problem) => Login::Wrong(problem),
            },
            wants_receipt: head.headers.get("x-blance-receipt").is_some_and(|v| v == "1"),
            query: head.uri.query().map(str::to_owned),
            headers: head.headers,
            network,
        };
        match target {
            Target::Hello => answers::json(200, r#"{"ok":true}"#),
            Target::Generate(_) => self.generate(visit, body).await,
            Target::CountTokens => self.count_door(visit, body).await,
            Target::Models => self.models_door(visit, None).await,
            Target::Model(name) => self.models_door(visit, Some(name)).await,
        }
    }
}

/// Browsers ask before they send a key to another site. Everybody may.
fn preflight() -> Response<Body> {
    let mut answer = Response::new(Body::empty());
    *answer.status_mut() = StatusCode::NO_CONTENT;
    let out = answer.headers_mut();
    headers::set(out, header::ACCESS_CONTROL_ALLOW_METHODS.as_str(), "GET, POST, OPTIONS");
    headers::set(out, header::ACCESS_CONTROL_ALLOW_HEADERS.as_str(), "authorization, *");
    headers::set(out, header::ACCESS_CONTROL_MAX_AGE.as_str(), "86400");
    answer
}

/// How an address stands in the row of a request.
pub(crate) fn shown_ip(ip: IpAddr) -> String {
    ip.to_canonical().to_string()
}

/// Whether the client waits for our word before it sends its body.
pub(crate) fn waits_for_us(headers: &HeaderMap) -> bool {
    headers.contains_key(header::EXPECT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relay_5_2_every_path_and_its_two_common_mistakes() {
        let generate = |endpoint| Some(Target::Generate(endpoint));
        for (path, target) in [
            ("/v1/messages", generate(Endpoint::Messages)),
            ("/v1/v1/messages", generate(Endpoint::Messages)),
            ("/v1/messages/count_tokens", Some(Target::CountTokens)),
            ("/v1/v1/messages/count_tokens", Some(Target::CountTokens)),
            ("/v1/chat/completions", generate(Endpoint::Chat)),
            ("/chat/completions", generate(Endpoint::Chat)),
            ("/v1/v1/chat/completions", generate(Endpoint::Chat)),
            ("/v1/responses", generate(Endpoint::Responses)),
            ("/responses", generate(Endpoint::Responses)),
            ("/v1/embeddings", generate(Endpoint::Embeddings)),
            ("/embeddings", generate(Endpoint::Embeddings)),
            ("/v1/models", Some(Target::Models)),
            ("/models", Some(Target::Models)),
            ("/v1/models/claude-opus-5-6", Some(Target::Model("claude-opus-5-6".to_owned()))),
            ("/models/a%2Fb", Some(Target::Model("a/b".to_owned()))),
            ("/v1/models/maker/name", Some(Target::Model("maker/name".to_owned()))),
            ("/api/hello", Some(Target::Hello)),
            ("/messages", None),
            ("/v1", None),
            ("/v1/", None),
            ("/v1/models/", None),
            ("/v1/files", None),
            ("/v1/messages/batches", None),
            ("/v1/v1/v1/messages", None),
            ("/v1messages", None),
            ("/", None),
        ] {
            assert_eq!(Target::of(path), target, "{path}");
        }
    }
}
