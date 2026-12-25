//! The two layers around every handler.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{FromRequestParts, RawPathParams, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderName, HeaderValue, header};
use axum::middleware::Next;
use axum::response::{IntoResponse as _, Response};
use blance_accounts::programs::{Grant, TokenError};
use blance_common::{Id, Network, Req};
use blance_shapes::{Code, Scope};
use blance_vault::same;

use crate::Api;
use crate::answer::{Form, Refusal};
use crate::bot::READY;
use crate::limits::Limit;
use crate::table::Need;

/// Calls from one network, over all addresses. Many people can share one, so it is high.
const NETWORK: Limit = Limit::a_minute("network", 1_200);
/// The header in which the bot names the person who writes to it.
pub(crate) const PERSON: HeaderName = HeaderName::from_static("x-blance-telegram-user");
const REQUEST_ID: HeaderName = HeaderName::from_static("x-request-id");

/// What one address asks for.
#[derive(Clone)]
pub(crate) struct Guard {
    pub api: Arc<Api>,
    pub need: Need,
    pub limit: Option<Limit>,
}

/// A program that has shown a token with the right scope. Only [`guard`] makes one.
#[derive(Clone)]
pub(crate) struct Caller {
    pub api: Arc<Api>,
    pub grant: Arc<Grant>,
    pub network: Network,
}

impl<S: Sync> FromRequestParts<S> for Caller {
    type Rejection = Refusal;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Refusal> {
        parts
            .extensions
            .get()
            .cloned()
            .ok_or_else(|| Refusal::broken(&"an address without a scope asked for the caller"))
    }
}

/// Behind which of the two listeners an address is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    /// Everybody comes here, and the server says from which network.
    Outside,
    /// Only the bot does.
    Inside,
}

/// The outermost layer. No handler can see a cookie, forget `no-store`, or answer in another form.
pub(crate) async fn complete(
    State((api, side)): State<(Arc<Api>, Side)>,
    mut request: Request,
    next: Next,
) -> Response {
    let id = Id::<Req>::random();
    let path = request.uri().path().to_owned();
    request.headers_mut().remove(header::COOKIE);
    let may_enter = if side == Side::Outside { api.may_enter(&request) } else { Ok(()) };
    let mut answer = match may_enter {
        Ok(()) => next.run(request).await,
        Err(refusal) => refusal.into_response(),
    };
    if let Some(refusal) = answer.extensions_mut().remove::<Refusal>() {
        if let Some(cause) = &refusal.cause {
            tracing::error!(request_id = %id, cause, "a call to the account API failed");
        }
        // The list of methods that the router has found out.
        let allowed = answer.headers_mut().remove(header::ALLOW);
        answer = refusal.write(Form::of(&path), id);
        answer.headers_mut().extend(allowed.map(|allowed| (header::ALLOW, allowed)));
    }
    finish(answer.headers_mut(), &path, id);
    answer
}

fn finish(headers: &mut HeaderMap, path: &str, id: Id<Req>) {
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    if path.starts_with("/oauth/") {
        // RFC 6749 5.1 wants both.
        headers.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    }
    // An answer of a model has its own number already.
    if let Ok(id) = HeaderValue::from_str(&id.to_string()) {
        headers.entry(REQUEST_ID).or_insert(id);
    }
}

impl Api {
    /// Whether this network may call at all.
    fn may_enter(&self, request: &Request) -> Result<(), Refusal> {
        let network = request.extensions().get::<Network>();
        let network = network.ok_or_else(|| Refusal::broken(&"the server put no Network into a request"))?;
        let counted = self.limits.count(NETWORK, &network.net(), self.store.now());
        counted.map_err(|wait| Refusal::too_often("Too many calls from this network in a short time.", wait))
    }

    /// Checks the token of a program.
    async fn who_calls(&self, headers: &HeaderMap, scope: Scope, network: &Network) -> Result<Grant, Refusal> {
        const NONE: &str = "No token was sent. Use the header \"Authorization: Bearer blc_pt_…\".";
        let token = bearer(headers);
        let grant = match token {
            Some(token) => self.accounts.token(token, scope, network).await,
            None => Err(TokenError::Invalid),
        };
        grant.map_err(|error| match error {
            TokenError::Invalid => {
                // The right token is served all the same: only whoever has none is told to wait.
                let limit = Limit::a_minute("wrong token", self.store.settings().limits.bad_keys_per_minute);
                if let Err(wait) = self.limits.count(limit, &network.net(), self.store.now()) {
                    return Refusal::too_often("Too many calls with a token that is not valid.", wait);
                }
                match token {
                    None => Refusal::with(Code::TokenInvalid, NONE),
                    Some(key) if key.starts_with("sk-") => {
                        Refusal::with(Code::TokenInvalid, "This is an API key. The account API needs a token.")
                    }
                    Some(_) => error.into(),
                }
            }
            other => other.into(),
        })
    }

    /// Refuses when another server is the one to ask.
    pub(crate) fn has_the_jobs(&self) -> Result<(), Refusal> {
        if self.store.is_active() {
            return Ok(());
        }
        Err(Refusal::with(Code::Busy, "Another server has the jobs. Ask that one.").after(Duration::from_secs(1)))
    }

    fn is_bot(&self, headers: &HeaderMap) -> bool {
        let wanted = self.config.bot_token.as_ref();
        wanted.zip(bearer(headers)).is_some_and(|(wanted, sent)| same(wanted.expose().as_bytes(), sent.as_bytes()))
    }
}

/// Asks for what an address needs, counts, and tells the handler who it is.
pub(crate) async fn guard(State(rules): State<Guard>, request: Request, next: Next) -> Response {
    match admit(&rules, request).await {
        Ok(request) => next.run(request).await,
        Err(refusal) => refusal.into_response(),
    }
}

async fn admit(rules: &Guard, request: Request) -> Result<Request, Refusal> {
    let api = &rules.api;
    let (mut parts, body) = request.into_parts();
    let network = parts.extensions.get::<Network>().cloned().unwrap_or_else(Network::local);
    let who = match rules.need {
        Need::Token(scope) => {
            let grant = Arc::new(api.who_calls(&parts.headers, scope, &network).await?);
            let who = grant.customer.id.to_string();
            parts.extensions.insert(Caller { api: api.clone(), grant, network });
            who
        }
        Need::Nothing => network.net(),
        Need::Bot => {
            if !api.is_bot(&parts.headers) {
                return Err(Refusal::with(Code::TokenInvalid, "Only the bot is let in here."));
            }
            if parts.uri.path() != READY {
                api.has_the_jobs()?;
            }
            person(&mut parts).await
        }
    };
    if let Some(limit) = rules.limit
        && let Err(wait) = api.limits.count(limit, &who, api.store.now())
    {
        return Err(Refusal::too_often("Too many calls in a short time.", wait));
    }
    Ok(Request::from_parts(parts, body))
}

/// For whom the bot asks, as it stands in the address or the header.
async fn person(parts: &mut Parts) -> String {
    let named = parts.headers.get(PERSON).and_then(|name| name.to_str().ok()).map(str::to_owned);
    let path = RawPathParams::from_request_parts(parts, &()).await.ok();
    let in_path = path.and_then(|path| path.iter().find(|(name, _)| *name == "person").map(|(_, id)| id.to_owned()));
    let mut who = in_path.or(named).unwrap_or_default();
    // `04242` and `+4242` are refused later. Until then they must not have counters of their own.
    if let Ok(number) = who.parse::<i64>() {
        return number.to_string();
    }
    who.truncate(who.floor_char_boundary(20));
    who
}

/// What stands behind `Bearer`. Two such headers are none: a proxy in between could read the other one.
fn bearer(headers: &HeaderMap) -> Option<&str> {
    let mut all = headers.get_all(header::AUTHORIZATION).iter();
    let (Some(one), None) = (all.next(), all.next()) else { return None };
    let (kind, token) = one.to_str().ok()?.trim().split_once(' ')?;
    kind.eq_ignore_ascii_case("bearer").then(|| token.trim()).filter(|token| !token.is_empty())
}

/// How often a program may read, for an account with all its devices and scripts.
pub(crate) const LOOK: Limit = Limit::a_minute("look", 300);
/// Sums over many requests.
pub(crate) const SUMS: Limit = Limit::a_minute("sums", 120);
/// Changes of keys.
pub(crate) const CHANGE: Limit = Limit::a_minute("change", 60);
/// New keys.
pub(crate) const MAKE: Limit = Limit::a_minute("make", 20);
/// New connections for live events.
pub(crate) const LISTEN: Limit = Limit::a_minute("listen", 30);
/// Programs that wait for somebody to type their code ask every 5 seconds; a network has at most 20 of them.
pub(crate) const TOKEN: Limit = Limit::a_minute("token", 300);
/// New sign-ins with a code.
pub(crate) const START: Limit = Limit::a_minute("start", 30);
/// Signing out.
pub(crate) const REVOKE: Limit = Limit::a_minute("revoke", 60);
/// What one Telegram user may press.
pub(crate) const PRESS: Limit = Limit { name: "press", most: 120, per: Duration::from_secs(60) };
/// What one Telegram user may write to a model.
pub(crate) const CHAT: Limit = Limit::a_minute("chat", 20);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_documentation_names_the_limits_that_count() {
        let page = include_str!("../../site/content/docs/account-api.md");
        let table = page.split_once("## Limits").unwrap().1.split_once("## Errors").unwrap().0;
        let most = |starts: &str| {
            let row = table.lines().find(|line| line.starts_with(&format!("| {starts}"))).unwrap();
            row.trim_end_matches(" |").rsplit_once("| ").unwrap().1.parse::<u32>().unwrap()
        };
        assert_eq!(most("Reading"), LOOK.most);
        assert_eq!(most("Adding up"), SUMS.most);
        assert_eq!(most("Changing"), CHANGE.most);
        assert_eq!(most("Making"), MAKE.most);
        assert_eq!(most("Connecting"), LISTEN.most);
    }

    #[test]
    fn a_token_stands_behind_bearer_and_only_once() {
        let read = |lines: &[&str]| {
            let mut headers = HeaderMap::new();
            for line in lines {
                headers.append(header::AUTHORIZATION, line.parse().unwrap());
            }
            bearer(&headers).map(str::to_owned)
        };
        assert_eq!(read(&["Bearer abc"]).as_deref(), Some("abc"));
        assert_eq!(read(&["bearer  abc "]).as_deref(), Some("abc"));
        for wrong in [&[][..], &["abc"], &["Basic abc"], &["Bearer "], &["Bearer a", "Bearer b"]] {
            assert_eq!(read(wrong), None, "{wrong:?}");
        }
    }
}
