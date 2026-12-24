//! A model provider: Anthropic's and OpenAI's formats on one address.

mod answer;
mod anthropic;
mod ask;
mod chat;
mod check;
mod error;
#[rustfmt::skip]
mod fields;
mod lists;
mod play;
mod responses;

pub use answer::{Answer, Block, Iteration, Stop, ThinkingBlock};
pub use ask::{Ask, Endpoint};
pub use error::{ApiError, OWNER_HEADERS};

use std::collections::VecDeque;
use std::fmt;
use std::ops::Deref;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use answer::What;
use axum::body::Body;
use http::{HeaderName, HeaderValue, Response, header};
use play::{ErrorEvent, Events};
use serde_json::{Value, json};

use crate::net::{Call, Lost, Options, Reply, Server, Tls, lock};

/// `created` of every answer.
const CREATED: i64 = 1_790_000_000;

const KEY: &str = "sk-mock-provider-key";

/// Whose OpenAI format the stand-in speaks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Flavour {
    /// OpenAI itself: `max_tokens` and `n` are refused.
    #[default]
    OpenAi,
    /// Another maker with the same format: the fields that only OpenAI has are refused.
    OtherMaker,
}

type Rule = Arc<dyn Fn(&Ask) -> Option<Answer> + Send + Sync>;

struct Script {
    queue: VecDeque<(Option<Endpoint>, Answer)>,
    rules: Vec<Rule>,
    otherwise: Answer,
    keys: Vec<String>,
    refused: Vec<String>,
}

struct State {
    flavour: Flavour,
    /// The catalogue. When `closed`, other names are 404.
    models: Vec<String>,
    closed: bool,
    script: Mutex<Script>,
}

/// Settings of a [`MockModel`].
#[derive(Clone, Debug)]
pub struct MockModelBuilder {
    options: Options,
    flavour: Flavour,
    keys: Vec<String>,
    models: Vec<String>,
    closed: bool,
    otherwise: Answer,
}

impl Default for MockModelBuilder {
    fn default() -> Self {
        Self {
            // Anthropic takes 128 MB.
            options: Options { most_body: 128 << 20, ..Options::default() },
            flavour: Flavour::OpenAi,
            keys: vec![KEY.to_owned()],
            models: ["claude-opus-5-6", "claude-sonnet-5-6", "claude-haiku-5-5", "gpt-6.2-sol", "gpt-5.4-mini"]
                .map(str::to_owned)
                .to_vec(),
            closed: false,
            otherwise: Answer::default(),
        }
    }
}

impl MockModelBuilder {
    /// The keys that work. One, [`MockModel::key`], without this.
    #[must_use]
    pub fn keys(mut self, keys: &[&str]) -> Self {
        self.keys = keys.iter().map(|&key| key.to_owned()).collect();
        self
    }

    /// The catalogue; any other name is answered with 404. Without this every name works.
    #[must_use]
    pub fn only_models(mut self, names: &[&str]) -> Self {
        self.models = names.iter().map(|&name| name.to_owned()).collect();
        self.closed = true;
        self
    }

    /// TLS with HTTP/2 and HTTP/1.1. Clients must trust [`crate::TestCa::shared`].
    #[must_use]
    pub fn tls(mut self) -> Self {
        self.options.tls = Tls::Http2;
        self
    }

    /// TLS that offers only HTTP/1.1.
    #[must_use]
    pub fn tls_http1(mut self) -> Self {
        self.options.tls = Tls::Http1;
        self
    }

    /// How many streams one HTTP/2 connection may have. 100 without this.
    #[must_use]
    pub fn most_streams(mut self, count: u32) -> Self {
        self.options.most_streams = count;
        self
    }

    /// Closes connections that had no request for this long.
    #[must_use]
    pub fn idle_close(mut self, after: Duration) -> Self {
        self.options.idle_close = Some(after);
        self
    }

    /// Speaks the OpenAI format of another maker.
    #[must_use]
    pub fn other_maker(mut self) -> Self {
        self.flavour = Flavour::OtherMaker;
        self
    }

    /// The answer when nothing else is scripted.
    #[must_use]
    pub fn otherwise(mut self, answer: Answer) -> Self {
        self.otherwise = answer;
        self
    }

    /// Starts it on a free port.
    pub async fn start(self) -> MockModel {
        let state = Arc::new(State {
            flavour: self.flavour,
            models: self.models,
            closed: self.closed,
            script: Mutex::new(Script {
                queue: VecDeque::new(),
                rules: Vec::new(),
                otherwise: self.otherwise,
                keys: self.keys.clone(),
                refused: Vec::new(),
            }),
        });
        let own = Arc::clone(&state);
        let server = Server::start(self.options, move |call| {
            let state = Arc::clone(&state);
            async move { state.handle(call).await }
        })
        .await;
        MockModel { server, state: own, key: self.keys.into_iter().next().unwrap_or_default() }
    }
}

/// A model provider. It answers both formats on one address and refuses what the real services refuse: fields outside
/// the official list of the endpoint, a missing `max_tokens`, a wrong `anthropic-version`, a wrong key.
///
/// Answers are looked up in this order: [`MockModel::next`], [`MockModel::when`], [`MockModel::always`].
/// [`Server::seen`] has the requests.
pub struct MockModel {
    server: Server,
    state: Arc<State>,
    key: String,
}

impl Deref for MockModel {
    type Target = Server;

    fn deref(&self) -> &Server {
        &self.server
    }
}

impl fmt::Debug for MockModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MockModel({})", self.server.url())
    }
}

impl MockModel {
    /// A provider that says "Hello from the mock model." to every correct request.
    pub async fn start() -> Self {
        Self::builder().start().await
    }

    /// One with other settings.
    pub fn builder() -> MockModelBuilder {
        MockModelBuilder::default()
    }

    /// The key that works.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// The next request that makes a model work gets this answer. Several are used one after the other.
    pub fn next(&self, answer: Answer) {
        lock(&self.state.script).queue.push_back((None, answer));
    }

    /// The next request to this endpoint gets this answer.
    pub fn next_for(&self, endpoint: Endpoint, answer: Answer) {
        lock(&self.state.script).queue.push_back((Some(endpoint), answer));
    }

    /// Requests for which `rule` returns an answer get it. The rule that was added last is asked first.
    pub fn when(&self, rule: impl Fn(&Ask) -> Option<Answer> + Send + Sync + 'static) {
        lock(&self.state.script).rules.push(Arc::new(rule));
    }

    /// The answer for all other requests that make a model work.
    pub fn always(&self, answer: Answer) {
        lock(&self.state.script).otherwise = answer;
    }

    /// Forgets the script: only the default answer is left.
    pub fn reset(&self) {
        let mut script = lock(&self.state.script);
        script.queue.clear();
        script.rules.clear();
        script.otherwise = Answer::default();
    }

    /// The keys that work from now on. A removed key gets 401 everywhere, also when models are listed.
    pub fn set_keys(&self, keys: &[&str]) {
        lock(&self.state.script).keys = keys.iter().map(|&key| key.to_owned()).collect();
    }

    /// Requests that the stand-in refused by itself, because the real service would. Most tests expect none.
    pub fn refused(&self) -> Vec<String> {
        lock(&self.state.script).refused.clone()
    }

    /// How many requests made a model work and were answered with 200, that is, would have cost money.
    pub fn paid_calls(&self) -> usize {
        let paid = |call: &Call| {
            call.status() == Some(200) && Endpoint::of(&call.path).is_some_and(|endpoint| endpoint.generates())
        };
        self.server.seen().iter().filter(|call| paid(call)).count()
    }
}

/// The official shape of an answer, before it is sent.
struct Shown {
    events: Events,
    error_event: ErrorEvent,
    stream: bool,
}

impl State {
    async fn handle(self: Arc<Self>, call: Call) -> Reply {
        let request_id = format!("req_mock{:016}", call.number);
        let endpoint = Endpoint::of(&call.path);
        let anthropic = match &endpoint {
            Some(Endpoint::Models) | None => {
                call.header("anthropic-version").is_some() || call.path.starts_with("/v1/messages")
            }
            Some(endpoint) => matches!(endpoint, Endpoint::Messages | Endpoint::CountTokens | Endpoint::Hello),
        };
        let checked = match endpoint {
            None => {
                let text = format!("Invalid URL ({} {})", call.method, call.path);
                Err(ApiError::new(404, if anthropic { "not_found_error" } else { "invalid_request_error" }, &text))
            }
            Some(endpoint) => self.check(endpoint, call, anthropic),
        };
        let ask = match checked {
            Ok(ask) => ask,
            Err(error) => {
                lock(&self.script).refused.push(format!("{}: {}", error.status, error.message));
                return Ok(whole(&Answer::error(error), anthropic, &request_id, None));
            }
        };
        self.answer(ask, anthropic, &request_id).await
    }

    fn check(&self, endpoint: Endpoint, call: Call, anthropic: bool) -> Result<Ask, ApiError> {
        if endpoint == Endpoint::Hello {
            check::body(&endpoint, self.flavour, &call)?;
            return Ok(Ask {
                endpoint,
                model: String::new(),
                key: String::new(),
                stream: false,
                body: Value::Null,
                call,
            });
        }
        let key = self.key(&call, anthropic)?;
        let body = check::body(&endpoint, self.flavour, &call)?;
        let model = body["model"].as_str().unwrap_or_default().to_owned();
        if self.closed && !model.is_empty() && !self.models.contains(&model) {
            return Err(ApiError::model_not_found(&model));
        }
        let stream = body["stream"].as_bool().unwrap_or(false);
        Ok(Ask { endpoint, model, key, stream, body, call })
    }

    /// The key of a request, if it works.
    fn key(&self, call: &Call, anthropic: bool) -> Result<String, ApiError> {
        if call.headers.contains_key(header::ORIGIN) && anthropic {
            return Err(ApiError::cors());
        }
        // The only value that fits the owner's key is the owner's own; whatever a customer sends does not.
        for name in ["openai-organization", "openai-project"] {
            if call.header(name).is_some_and(|value| !OWNER_HEADERS.contains(&(name, value.as_str()))) {
                let text = format!("{name} header should match the organization of the API key");
                return Err(ApiError::new(401, "invalid_request_error", &text).code("mismatched_organization"));
            }
        }
        let bearer = call.header("authorization").and_then(|v| v.strip_prefix("Bearer ").map(str::to_owned));
        let own = call.header("x-api-key").filter(|_| anthropic);
        if bearer.is_some() && own.is_some() && bearer != own {
            return Err(ApiError::bad_key());
        }
        let keys = lock(&self.script).keys.clone();
        match own.or(bearer) {
            Some(key) if keys.contains(&key) => Ok(key),
            Some(_) if anthropic => Err(ApiError::bad_key()),
            Some(_) => {
                Err(ApiError::new(401, "invalid_request_error", "Incorrect API key provided.").code("invalid_api_key"))
            }
            None => {
                let text = if anthropic { "x-api-key header is required" } else { "You didn't provide an API key." };
                let kind = if anthropic { "authentication_error" } else { "invalid_request_error" };
                Err(ApiError::new(401, kind, text).should_retry(false))
            }
        }
    }

    /// The scripted answer for a request, or the default.
    fn choose(&self, ask: &Ask) -> Option<Answer> {
        let mut script = lock(&self.script);
        let fits = |wanted: &Option<Endpoint>| match wanted {
            Some(wanted) => *wanted == ask.endpoint,
            None => ask.endpoint.generates(),
        };
        if let Some(at) = script.queue.iter().position(|(wanted, _)| fits(wanted)) {
            return script.queue.remove(at).map(|(_, answer)| answer);
        }
        let rules: Vec<Rule> = script.rules.iter().rev().cloned().collect();
        let otherwise = script.otherwise.clone();
        // A rule may ask the stand-in itself.
        drop(script);
        rules.iter().find_map(|rule| rule(ask)).or_else(|| ask.endpoint.generates().then_some(otherwise))
    }

    async fn answer(&self, ask: Ask, anthropic: bool, request_id: &str) -> Reply {
        let mut answer = self.choose(&ask);
        if let Some(answer) = &mut answer {
            answer.name_the_calls(ask.call.number, anthropic);
        }
        if let Some(answer) = &answer {
            answer.play.before_status().await;
            match answer.what {
                What::Hang => std::future::pending::<()>().await,
                What::Lost => return Err(Lost),
                _ => {}
            }
        }
        let shown = match self.show(&ask, answer.as_ref(), request_id) {
            Ok(Some(shown)) => shown,
            Ok(None) => return Ok(whole(&answer.unwrap_or_default(), anthropic, request_id, None)),
            Err(error) => return Ok(whole(&Answer::error(error), anthropic, request_id, None)),
        };
        let answer = answer.unwrap_or_default();
        if shown.stream || !answer.play.is_plain() {
            let kind = if shown.stream { "text/event-stream; charset=utf-8" } else { "application/json" };
            let body = answer.play.clone().body(shown.events, shown.error_event);
            return Ok(dress(&answer, anthropic, request_id, kind, body));
        }
        let text: String = shown.events.collect();
        Ok(whole(&answer, anthropic, request_id, Some(text)))
    }

    /// Writes an answer in the format of the endpoint. `None`: it is not something a model says.
    fn show(&self, ask: &Ask, answer: Option<&Answer>, request_id: &str) -> Result<Option<Shown>, ApiError> {
        let fallback = Answer::default();
        let answer = answer.unwrap_or(&fallback);
        let once = |value: &Value| -> Events { Box::new(std::iter::once(value.to_string())) };
        let id = format!("mock{:018}", ask.call.number);
        let (own_id, own_ask) = (request_id.to_owned(), ask.clone());
        let mut error_event: ErrorEvent = Box::new(move |error, _| format!("data: {}\n\n", error.body(false, &own_id)));
        let events = match (&answer.what, &ask.endpoint) {
            (What::Error(_) | What::Raw { .. } | What::Hang | What::Lost, _) => return Ok(None),
            (_, Endpoint::Hello) => once(&json!({"ok": true})),
            (_, Endpoint::Models) => {
                let anthropic = ask.call.header("anthropic-version").is_some();
                once(&lists::models(&self.models, &ask.call.path, anthropic)?)
            }
            (_, Endpoint::CountTokens) => once(&json!({"input_tokens": answer.tokens(None).total_input()})),
            (_, Endpoint::CountInput) => {
                let tokens = answer.tokens(None).total_input();
                once(&json!({"object": "response.input_tokens", "input_tokens": tokens}))
            }
            (What::Tokens(_), _) => {
                return Err(ApiError::invalid("The script has a count for a request that generates."));
            }
            (What::Message(message), Endpoint::Messages) => {
                let own_id = request_id.to_owned();
                error_event = Box::new(move |error, _| anthropic::error_event(error, &own_id));
                let id = format!("msg_{id}");
                if ask.stream {
                    anthropic::events(message, ask, &id)
                } else {
                    once(&anthropic::whole(message, ask, &id))
                }
            }
            (What::Message(message), Endpoint::Chat) if ask.stream => chat::events(message, ask, self.flavour, &id),
            (What::Message(message), Endpoint::Chat) => once(&chat::whole(message, ask, self.flavour, &id)),
            (What::Message(message), Endpoint::Responses) => {
                let (own, own_id) = (message.clone(), id.clone());
                error_event = Box::new(move |error, at| responses::error_event(&own, &own_ask, &own_id, error, at));
                if ask.stream {
                    responses::events(message, ask, &id)
                } else {
                    once(&responses::whole(message, ask, &id))
                }
            }
            (What::Message(message), Endpoint::Embeddings) => once(&lists::embeddings(message, ask)),
        };
        Ok(Some(Shown { events, error_event, stream: ask.stream }))
    }
}

/// An answer that is sent in one piece: `text`, or what stands in the answer itself.
fn whole(answer: &Answer, anthropic: bool, request_id: &str, text: Option<String>) -> Response<Body> {
    let (kind, body) = match (&answer.what, text) {
        (_, Some(text)) => ("application/json".to_owned(), text.into()),
        (What::Error(error), None) => {
            ("application/json".to_owned(), error.body(anthropic, request_id).to_string().into())
        }
        (What::Raw { kind, body, .. }, None) => (kind.clone(), body.clone()),
        _ => ("application/json".to_owned(), "{}".into()),
    };
    dress(answer, anthropic, request_id, &kind, Body::from(body))
}

/// Adds the status and all the headers that the real services send.
fn dress(answer: &Answer, anthropic: bool, request_id: &str, kind: &str, body: Body) -> Response<Body> {
    let mut response = Response::new(body);
    *response.status_mut() = answer.status();
    let id = if anthropic { "request-id" } else { "x-request-id" };
    let own = [("content-type", kind), (id, request_id)];
    let scripted: &[(String, String)] = if let What::Error(error) = &answer.what { &error.headers } else { &[] };
    let more = answer.headers.iter().chain(scripted).map(|(name, value)| (name.as_str(), value.as_str()));
    for (name, value) in OWNER_HEADERS.iter().copied().chain(own).chain(more) {
        if let (Ok(name), Ok(value)) = (HeaderName::try_from(name), HeaderValue::from_str(value)) {
            response.headers_mut().insert(name, value);
        }
    }
    response
}
