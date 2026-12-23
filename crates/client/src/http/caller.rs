use std::time::Duration;

use blance_common::Secret;
use bytes::Bytes;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue, LOCATION};
use reqwest::{Method, RequestBuilder, Response};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::time::Instant;

use super::answer::short_wait;
use super::{Base, Http, decode, read_all, refusal};
use crate::pause::growing;
use crate::{Error, Refused};

/// The largest answer of the account API: a thousand keys with all their limits fit many times.
const LARGEST_ANSWER: usize = 8 * 1024 * 1024;
const LARGEST_ERROR: usize = 64 * 1024;
/// How often one call is sent at most.
const ATTEMPTS: u32 = 3;
/// Nobody waits longer for an answer than this without being told why.
const LONGEST_WAIT: Duration = Duration::from_secs(10);

/// Whether a call may be sent once more when nobody knows if the first one arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Again {
    /// It reads, or the server recognises the second one.
    Yes,
    /// Only when the first one certainly did nothing.
    OnlyIfNotDone,
    /// Only when no connection stood.
    OnlyIfNotSent,
}

pub(crate) enum Body {
    None,
    Json(Bytes),
    Form(Bytes),
}

pub(crate) struct Call {
    pub method: Method,
    /// Path and query.
    pub path: String,
    pub headers: Vec<(HeaderName, HeaderValue)>,
    pub body: Body,
    pub again: Again,
}

impl Call {
    pub fn get(path: impl Into<String>) -> Self {
        Self { method: Method::GET, path: path.into(), headers: Vec::new(), body: Body::None, again: Again::Yes }
    }

    pub fn json<T: Serialize>(method: Method, path: impl Into<String>, body: &T, again: Again) -> Result<Self, Error> {
        let body = serde_json::to_vec(body).map_err(|_| Error::Wrong("This cannot be sent.".to_owned()))?;
        Ok(Self { method, path: path.into(), headers: Vec::new(), body: Body::Json(body.into()), again })
    }

    /// Without a value that cannot stand in a header, the call goes out without the header.
    pub fn header(mut self, name: &'static str, value: &str) -> Self {
        if let Ok(value) = HeaderValue::from_str(value) {
            self.headers.push((HeaderName::from_static(name), value));
        }
        self
    }
}

/// One door, spoken to with one credential.
#[derive(Clone)]
pub(crate) struct Caller {
    pub http: Http,
    pub base: Base,
    pub bearer: Option<Secret<String>>,
    /// Sent with every call.
    pub extra: Vec<(HeaderName, HeaderValue)>,
}

impl Caller {
    pub fn new(http: &Http, base: Base, bearer: Option<Secret<String>>) -> Self {
        Self { http: http.clone(), base, bearer, extra: Vec::new() }
    }

    pub fn request(&self, call: &Call) -> RequestBuilder {
        let mut request = self.http.connections(&self.base).request(call.method.clone(), self.base.at(&call.path));
        if let Some(bearer) = &self.bearer
            && let Ok(mut value) = HeaderValue::from_str(&format!("Bearer {}", bearer.expose()))
        {
            value.set_sensitive(true);
            request = request.header(AUTHORIZATION, value);
        }
        for (name, value) in self.extra.iter().chain(&call.headers) {
            request = request.header(name.clone(), value.clone());
        }
        match &call.body {
            Body::None => request,
            Body::Json(body) => request.header(CONTENT_TYPE, "application/json").body(body.clone()),
            Body::Form(body) => request.header(CONTENT_TYPE, "application/x-www-form-urlencoded").body(body.clone()),
        }
    }

    /// Sends a call, again if that is safe and helps, and gives the body of a good answer.
    pub async fn send(&self, call: &Call) -> Result<Bytes, Error> {
        // One limit for all attempts together: a person is waiting.
        let until = Instant::now() + self.http.limits().answer;
        let mut attempt = 0;
        loop {
            attempt += 1;
            let error = match self.once(call, until).await {
                Ok(body) => return Ok(body),
                Err(error) => error,
            };
            match self.wait_before_again(call.again, &error, attempt) {
                Some(wait) if Instant::now() < until => self.http.pause(wait).await,
                _ => return Err(error.into()),
            }
        }
    }

    pub async fn typed<T: DeserializeOwned>(&self, call: &Call) -> Result<T, Error> {
        decode(&self.send(call).await?, &self.base)
    }

    fn wait_before_again(&self, again: Again, failed: &Failed, attempt: u32) -> Option<Duration> {
        if attempt >= ATTEMPTS {
            return None;
        }
        let backoff = growing(Duration::from_millis(300), attempt - 1, LONGEST_WAIT);
        match (&failed.error, again) {
            (Error::Refused(_), Again::OnlyIfNotSent) => None,
            (Error::Refused(refused), again) => {
                // A 500 can come after the work was done; the others are said before it begins.
                let safe = again == Again::Yes || (matches!(refused.status, 429 | 503) && refused.nothing_was_done());
                if !safe || !refused.can_retry() {
                    return None;
                }
                match refused.retry_after {
                    Some(_) => short_wait(refused, LONGEST_WAIT),
                    None => Some(backoff),
                }
            }
            (Error::Unreachable(_) | Error::Timeout(_) | Error::Broken(_), again) => {
                (failed.not_sent || again == Again::Yes).then_some(backoff)
            }
            _ => None,
        }
    }

    async fn once(&self, call: &Call, until: Instant) -> Result<Bytes, Failed> {
        let response = tokio::time::timeout_at(until, self.request(call).send())
            .await
            .map_err(|_| Failed::sent(Error::Timeout(self.base.host().to_owned())))?
            .map_err(|error| Failed { not_sent: not_sent(&error), error: trouble(&error, &self.base) })?;
        let response = self.good(response, until).await.map_err(Failed::sent)?;
        read_all(response, &self.base, LARGEST_ANSWER, until).await.map_err(Failed::sent)
    }

    /// Lets a good answer through and reads any other as an error.
    pub async fn good(&self, response: Response, until: Instant) -> Result<Response, Error> {
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        if status.is_redirection() {
            let to = response.headers().get(LOCATION).and_then(|v| v.to_str().ok()).unwrap_or("another address");
            return Err(Error::Moved { from: self.base.host().to_owned(), to: crate::text::short_line(to, 200) });
        }
        Err(Error::Refused(Box::new(self.read_refusal(response, until).await)))
    }

    async fn read_refusal(&self, response: Response, until: Instant) -> Refused {
        let (status, headers) = (response.status().as_u16(), response.headers().clone());
        // A broken error body changes nothing: the status alone already says that it did not work.
        let body = read_all(response, &self.base, LARGEST_ERROR, until).await.unwrap_or_default();
        refusal(status, &headers, &body, &self.base)
    }
}

/// An error, and whether the request certainly never left this computer.
struct Failed {
    not_sent: bool,
    error: Error,
}

impl Failed {
    const fn sent(error: Error) -> Self {
        Self { not_sent: false, error }
    }
}

impl From<Failed> for Error {
    fn from(failed: Failed) -> Self {
        failed.error
    }
}

/// No connection stood, so the server has not seen the request.
pub(crate) fn not_sent(error: &reqwest::Error) -> bool {
    error.is_connect() || error.is_builder()
}

/// Our own words for a failure of the connection. The library's text can contain addresses with their query.
pub(crate) fn trouble(error: &reqwest::Error, base: &Base) -> Error {
    let host = base.host().to_owned();
    if error.is_builder() {
        Error::Wrong("This cannot be sent.".to_owned())
    } else if error.is_connect() {
        Error::Unreachable(host)
    } else if error.is_timeout() {
        Error::Timeout(host)
    } else {
        Error::Broken(host)
    }
}

/// The headers of an answer as text.
pub(crate) fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}
