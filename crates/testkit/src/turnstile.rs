use std::collections::HashMap;
use std::fmt;
use std::ops::Deref;
use std::sync::{Arc, Mutex};

use http::Method;
use rand::RngExt as _;
use serde_json::{Value, json};

use crate::net::{Call, Fault, Faults, Options, Plain, Server, json_answer, lock, text_answer};

const SECRET: &str = "0x4AAAAAAAmock-turnstile-secret";

/// The widget for a browser: it fills in a fresh token for the action of every `.cf-turnstile` element.
const SCRIPT: &str = r#"(() => {
  const hidden = (box) => {
    let field = box.querySelector('[name="cf-turnstile-response"]');
    if (!field) {
      field = document.createElement('input');
      field.type = 'hidden';
      field.name = 'cf-turnstile-response';
      box.append(field);
    }
    return field;
  };
  const token = (action) => `page.${action || ''}.${Array.from(crypto.getRandomValues(new Uint8Array(16)), (b) => b.toString(16).padStart(2, '0')).join('')}`;
  // The real one draws itself in a frame of its own house, and `flexible` is never narrower than this.
  const house = document.currentScript && new URL(document.currentScript.src).origin;
  const draw = (box) => {
    if (box.querySelector('iframe') || !house) return;
    const frame = document.createElement('iframe');
    frame.title = 'Widget containing a security challenge';
    frame.src = house + '/turnstile/v0/frame';
    frame.style.cssText = 'display: block; border: none; width: 100%; min-width: 300px; height: 65px';
    box.append(frame);
  };
  const fill = (box, options) => {
    draw(box);
    const value = token((options && options.action) || box.dataset.action);
    hidden(box).value = value;
    const done = (options && options.callback) || window[box.dataset.callback];
    if (typeof done === 'function') done(value);
    return box;
  };
  const find = (box) => (typeof box === 'string' ? document.querySelector(box) : box);
  window.turnstile = {
    ready: (then) => then(),
    render: (box, options) => fill(find(box), options),
    reset: (box) => fill(find(box) || document.querySelector('.cf-turnstile')),
    remove: (box) => hidden(find(box)).remove(),
    getResponse: (box) => hidden(find(box) || document.querySelector('.cf-turnstile')).value,
  };
  const all = () => document.querySelectorAll('.cf-turnstile').forEach((box) => fill(box));
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', all);
  else all();
})();
"#;

/// What stands in the frame.
const FRAME: &str = "<!doctype html><html lang=en><title>Check</title><body><main><h1>You are a person</h1></main>";

#[derive(Clone, Debug)]
struct Token {
    action: String,
    hostname: String,
    expired: bool,
    /// The idempotency key of the first check: the same key may ask again.
    used_by: Option<String>,
}

struct State {
    hostname: Mutex<String>,
    tokens: Mutex<HashMap<String, Token>>,
    faults: Faults<()>,
}

/// Cloudflare Turnstile: `POST /turnstile/v0/siteverify`, and the widget script at `/turnstile/v0/api.js`.
pub struct MockTurnstile {
    server: Server,
    state: Arc<State>,
}

impl Deref for MockTurnstile {
    type Target = Server;

    fn deref(&self) -> &Server {
        &self.server
    }
}

impl fmt::Debug for MockTurnstile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MockTurnstile({})", self.server.url())
    }
}

impl MockTurnstile {
    /// Starts it on a free port. Tokens are made for the host `localhost`.
    pub async fn start() -> Self {
        let state = Arc::new(State {
            hostname: Mutex::new("localhost".to_owned()),
            tokens: Mutex::default(),
            faults: Faults::default(),
        });
        let own = Arc::clone(&state);
        let server = Server::start(Options { most_body: 64 << 10, ..Options::default() }, move |call| {
            let state = Arc::clone(&own);
            async move {
                match (&call.method, call.path.as_str()) {
                    (&Method::GET, "/turnstile/v0/api.js") => {
                        Ok(text_answer(200, "application/javascript; charset=utf-8", SCRIPT).response())
                    }
                    (&Method::GET, "/turnstile/v0/frame") => {
                        Ok(text_answer(200, "text/html; charset=utf-8", FRAME).response())
                    }
                    (&Method::POST, "/turnstile/v0/siteverify") => state.faults.run((), || state.verify(&call)).await,
                    _ => Ok(text_answer(404, "text/plain", "Not found").response()),
                }
            }
        })
        .await;
        Self { server, state }
    }

    /// `TURNSTILE_SITE_KEY`
    pub fn site_key(&self) -> &'static str {
        "0x4AAAAAAAmock-turnstile-site"
    }

    /// `TURNSTILE_SECRET_KEY`
    pub fn secret(&self) -> &'static str {
        SECRET
    }

    /// The host that new tokens belong to.
    pub fn use_hostname(&self, hostname: &str) {
        hostname.clone_into(&mut lock(&self.state.hostname));
    }

    /// A token as a visitor gets it who has passed the check for this action. It works once.
    pub fn token(&self, action: &str) -> String {
        let hostname = lock(&self.state.hostname).clone();
        self.token_for(action, &hostname)
    }

    /// A token that was made on another site.
    pub fn token_for(&self, action: &str, hostname: &str) -> String {
        let name = format!("0.mock-{:032x}", rand::rng().random::<u128>());
        let token = Token { action: action.to_owned(), hostname: hostname.to_owned(), expired: false, used_by: None };
        lock(&self.state.tokens).insert(name.clone(), token);
        name
    }

    /// Makes a token too old.
    pub fn expire(&self, token: &str) {
        if let Some(token) = lock(&self.state.tokens).get_mut(token) {
            token.expired = true;
        }
    }

    /// The next check goes wrong.
    pub fn fault(&self, fault: Fault) {
        self.state.faults.once((), fault);
    }

    /// Every check goes wrong until [`MockTurnstile::heal`].
    pub fn always(&self, fault: Fault) {
        self.state.faults.always((), fault);
    }

    /// Forgets all faults.
    pub fn heal(&self) {
        self.state.faults.clear();
    }
}

fn no(code: &str) -> Plain {
    json_answer(200, &json!({"success": false, "error-codes": [code], "messages": []}))
}

impl State {
    fn verify(&self, call: &Call) -> Plain {
        let fields: HashMap<String, String> =
            if call.header("content-type").unwrap_or_default().starts_with("application/json") {
                let body = call.json();
                let texts = |(key, value): (&String, &Value)| Some((key.clone(), value.as_str()?.to_owned()));
                body.as_object().into_iter().flatten().filter_map(texts).collect()
            } else {
                call.form().into_iter().collect()
            };
        let field = |name: &str| fields.get(name).map_or("", String::as_str);
        match field("secret") {
            "" => return no("missing-input-secret"),
            SECRET => {}
            _ => return no("invalid-input-secret"),
        }
        let name = field("response");
        if name.is_empty() {
            return no("missing-input-response");
        }
        let mut tokens = lock(&self.tokens);
        // The widget in a page makes its own tokens; each is remembered when it is first seen.
        if !tokens.contains_key(name)
            && let Some((action, _)) = name.strip_prefix("page.").and_then(|rest| rest.rsplit_once('.'))
        {
            let hostname = lock(&self.hostname).clone();
            tokens
                .insert(name.to_owned(), Token { action: action.to_owned(), hostname, expired: false, used_by: None });
        }
        let Some(token) = tokens.get_mut(name) else { return no("invalid-input-response") };
        let again = field("idempotency_key");
        let repeated = token.used_by.as_ref().is_some_and(|first| first.is_empty() || first != again);
        if token.expired || repeated {
            return no("timeout-or-duplicate");
        }
        token.used_by = Some(again.to_owned());
        json_answer(
            200,
            &json!({
                "success": true, "challenge_ts": "2026-12-23T07:00:00.000Z", "hostname": token.hostname,
                "error-codes": [], "action": token.action, "cdata": "", "metadata": {"interactive": false},
            }),
        )
    }
}
