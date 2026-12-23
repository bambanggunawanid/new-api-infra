//! The table of addresses: what a caller needs, and how often they may come.

use std::sync::Arc;

use axum::Router;
use axum::extract::Request;
use axum::handler::Handler;
use axum::http::Method;
use axum::middleware::from_fn_with_state;
use axum::routing::{MethodFilter, MethodRouter, any, on};
use blance_shapes::{Code, Scope};

use crate::Api;
use crate::answer::{Answer, Refusal};
use crate::door::{Guard, Side, complete, guard};
use crate::limits::Limit;

/// Who may call an address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    /// The token of a device or a personal token, with this scope.
    Token(Scope),
    /// Nobody has to show anything: the secret is in the form.
    Nothing,
    /// The bot, with its own token.
    Bot,
}

/// One address.
pub struct Route {
    pub method: Method,
    /// As the router writes it: `/api/v1/keys/{id}`.
    pub path: &'static str,
    pub need: Need,
    /// Counted for the account, the network or the Telegram user.
    pub limit: Option<Limit>,
    handler: MethodRouter<Arc<Api>>,
}

impl Route {
    pub(crate) fn new<H, T>(method: Method, path: &'static str, need: Need, limit: Option<Limit>, handler: H) -> Self
    where
        H: Handler<T, Arc<Api>>,
        T: 'static,
    {
        // Only methods that a filter exists for stand in the tables; the test that walks them would see another one.
        let filter = MethodFilter::try_from(method.clone()).unwrap_or(MethodFilter::GET);
        Self { method, path, need, limit, handler: on(filter, handler) }
    }
}

/// Puts a table behind the two layers. `rest` are the patterns under which nothing else is to answer.
pub(crate) fn router(api: Arc<Api>, side: Side, routes: Vec<Route>, rest: &[&str]) -> Router {
    let mut router = Router::new();
    for route in routes {
        let guarded = Guard { api: api.clone(), need: route.need, limit: route.limit };
        router = router.route(route.path, route.handler.route_layer(from_fn_with_state(guarded, guard)));
    }
    router = router.method_not_allowed_fallback(wrong_method);
    for path in rest {
        router = router.route(path, any(nothing_here));
    }
    // Not `layer`: that would also wrap the "not found" of the website, which shares the listener.
    router.with_state(api.clone()).route_layer(from_fn_with_state((api, side), complete))
}

async fn wrong_method() -> Answer {
    Err(Refusal::new(Code::MethodNotAllowed))
}

async fn nothing_here(_: Request) -> Answer {
    Err(Refusal::new(Code::NotFound))
}
