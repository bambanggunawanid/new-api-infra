//! What every request passes before its handler, and every answer after it.

use std::ops::Deref;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, Uri, header};
use axum::middleware::Next;
use axum::response::{IntoResponse as _, Response};
use blance_accounts::people::Stranger;
use blance_accounts::{AuthError, SetCookie, Visit};
use blance_common::{Network, random_base62};
use blance_store::StoreError;
use blance_ui::headers;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};

use super::answer::Answer;
use super::limits::Limit;
use super::web::Web;

/// Forms from one address (PAR-201). Many people can share one, so it is high.
const FORMS: Limit = Limit { name: "forms", most: 300, per: Duration::from_secs(60) };

const REQUEST_ID: header::HeaderName = header::HeaderName::from_static("x-request-id");

/// One request: where it comes from, who sent it, and the cookies its answer will set. Cheap to copy.
#[derive(Clone)]
pub struct Front(Arc<Inner>);

/// What [`Front`] shares between its copies.
pub struct Inner {
    web: Arc<Web>,
    network: Network,
    request_id: String,
    pub(super) headers: HeaderMap,
    pub(super) method: Method,
    uri: Uri,
    pub(super) standing: Standing,
    pub(super) stranger: Stranger,
    cookies: Mutex<Vec<HeaderValue>>,
}

/// What the cookie of the session said.
pub(super) enum Standing {
    In(Box<Visit>),
    Out,
    /// It had ended, or was ended now because two browsers used it.
    Over {
        used_twice: bool,
    },
    Failed(StoreError),
}

impl Deref for Front {
    type Target = Inner;

    fn deref(&self) -> &Inner {
        &self.0
    }
}

impl Inner {
    /// The handle with the other crates.
    pub fn web(&self) -> &Arc<Web> {
        &self.web
    }

    /// Where the request comes from.
    pub fn network(&self) -> &Network {
        &self.network
    }

    /// For the visitor to tell us, and for the log.
    pub fn request_id(&self) -> &str {
        &self.request_id
    }

    /// The headers of the request, for functions of the accounts that read cookies.
    pub fn headers(&self) -> &HeaderMap {
        &self.headers
    }

    /// Path and query of this page, for "Try again".
    pub fn address(&self) -> &str {
        self.uri.path_and_query().map_or("/", |address| address.as_str())
    }

    /// One cookie of the request.
    pub(super) fn cookie(&self, name: &str) -> Option<&str> {
        let lines = self.headers.get_all(header::COOKIE).iter().filter_map(|line| line.to_str().ok());
        lines.flat_map(|line| line.split(';')).find_map(|pair| pair.trim().strip_prefix(name)?.strip_prefix('='))
    }

    pub(super) fn add_cookie(&self, value: HeaderValue) {
        self.cookies.lock().unwrap_or_else(PoisonError::into_inner).push(value);
    }

    /// The cookies that the answer will carry, as far as it is made.
    pub(super) fn cookies_so_far(&self) -> Vec<HeaderValue> {
        self.cookies.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Cookies that the answer must carry, whatever the answer is.
    pub fn set_cookies(&self, cookies: &[SetCookie]) {
        let mut headers = HeaderMap::new();
        SetCookie::put(cookies, &mut headers);
        headers.into_iter().for_each(|(_, value)| self.add_cookie(value));
    }

    /// Counts one use of something. `Err`: 429.
    pub fn allow(&self, limit: Limit, who: &str) -> Result<(), Answer> {
        let counted = self.web.limits.count(limit, who, self.web.store.now());
        counted.map_err(|wait| Answer::too_many(wait.as_secs()))
    }
}

impl Front {
    /// 303 to a page of ours.
    pub fn go(&self, to: &str) -> Answer {
        Answer::see(to)
    }

    /// 303 to a program that waits on the visitor's own computer. Only for an address that the accounts have checked.
    pub fn go_to_program(&self, address: &str) -> Answer {
        Answer::see(address)
    }

    /// 303 after something worked, with one sentence for the next page: "The key is paused."
    pub fn done(&self, to: &str, says: &str) -> Answer {
        self.keep_message(true, says, None);
        Answer::see(to)
    }

    /// The same, and names what was changed so that the next page can mark its row: [`Front::what_changed`].
    pub fn changed(&self, to: &str, says: &str, what: &str) -> Answer {
        self.keep_message(true, says, Some(what));
        Answer::see(to)
    }

    /// The page on which a small form stood, for example the switch of a key in a list: it goes on there. `other` when that
    /// page was the form itself, or when the browser does not tell.
    pub fn came_from(&self, own: &str, other: &str) -> String {
        let said = self.headers.get(header::REFERER).and_then(|said| said.to_str().ok()).unwrap_or_default();
        let site = self.web.config.site.to_string();
        let path = said.strip_prefix(site.trim_end_matches('/')).unwrap_or_default();
        let is_other = path.split(['?', '#']).next() != Some(own) && (path == "/app" || path.starts_with("/app/"));
        let path = blance_accounts::people::return_to(path).filter(|_| is_other && path.len() < 1_000);
        path.unwrap_or_else(|| other.to_owned())
    }

    /// 303 after something did not work and there is no form to show again.
    pub fn sorry(&self, to: &str, says: &str) -> Answer {
        self.keep_message(false, says, None);
        Answer::see(to)
    }

    /// 303 to a step in between that leads back here when it is done.
    pub(super) fn go_and_return(&self, step: &str) -> Answer {
        // What was typed into a form is not kept, so only a page that was opened is worth coming back to.
        let is_page = self.method == Method::GET || self.method == Method::HEAD;
        let back = is_page.then(|| blance_accounts::people::return_to(self.address())).flatten();
        match back {
            Some(back) if back != "/app" => Answer::see(&with_return(step, &back)),
            _ => Answer::see(step),
        }
    }
}

/// An address with `return_to` behind it.
pub(crate) fn with_return(step: &str, back: &str) -> String {
    const PLAIN: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'/');
    let sign = if step.contains('?') { '&' } else { '?' };
    format!("{step}{sign}return_to={}", utf8_percent_encode(back, PLAIN))
}

/// Reads who is there, runs the handler, and completes its answer.
pub(super) async fn around(State(web): State<Arc<Web>>, mut request: Request, next: Next) -> Response {
    let Some(network) = request.extensions().get::<Network>().cloned() else {
        return Answer::broken(&"the server put no Network into a request").into_response();
    };
    let is_change = !matches!(*request.method(), Method::GET | Method::HEAD);
    if is_change && let Err(wait) = web.limits.count(FORMS, &network.net(), web.store.now()) {
        return complete(Answer::too_many(wait.as_secs()).into_response(), "", Vec::new());
    }
    let headers = request.headers().clone();
    let mut cookies = Vec::new();
    let standing = match web.accounts.visit(&headers, &network).await {
        Ok(Some(mut visit)) => {
            cookies = std::mem::take(&mut visit.set_cookies);
            Standing::In(Box::new(visit))
        }
        Ok(None) => Standing::Out,
        Err(AuthError::Ended { clear }) => {
            cookies = clear;
            Standing::Over { used_twice: false }
        }
        Err(AuthError::UsedTwice { clear }) => {
            cookies = clear;
            Standing::Over { used_twice: true }
        }
        Err(AuthError::Store(error)) => Standing::Failed(error),
    };
    let known = headers.get(REQUEST_ID).and_then(|id| id.to_str().ok()).unwrap_or(&network.ray);
    let is_id = (8..=64).contains(&known.len()) && known.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    let request_id = if is_id { known.to_owned() } else { random_base62(16) };
    let front = Front(Arc::new(Inner {
        web,
        network,
        request_id,
        method: request.method().clone(),
        uri: request.uri().clone(),
        standing,
        stranger: Stranger::read(&headers),
        headers,
        cookies: Mutex::default(),
    }));
    front.set_cookies(&cookies);
    request.extensions_mut().insert(front.clone());
    let response = next.run(request).await;
    let cookies = std::mem::take(&mut *front.cookies.lock().unwrap_or_else(PoisonError::into_inner));
    complete(response, &front.request_id, cookies)
}

/// Nothing here may be stored, found by a search engine or framed, and no handler can forget it.
fn complete(mut response: Response, request_id: &str, cookies: Vec<HeaderValue>) -> Response {
    let out = response.headers_mut();
    for (name, value) in headers::for_page(headers::Kind::Page, true) {
        let name = header::HeaderName::from_static(name);
        out.entry(name).or_insert(HeaderValue::from_static(value));
    }
    if let Ok(id) = HeaderValue::from_str(request_id)
        && !request_id.is_empty()
    {
        out.insert(REQUEST_ID, id);
    }
    // The last one wins: a new session follows the removal of an old one.
    for cookie in cookies {
        out.append(header::SET_COOKIE, cookie);
    }
    response
}
