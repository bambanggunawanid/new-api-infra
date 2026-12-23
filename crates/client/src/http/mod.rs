//! Every request of this library goes through here: one place for time limits, size limits, redirects and attempts.

mod answer;
mod caller;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use blance_common::{Clock, Id, Ms, Origin, Req, SharedClock, SystemClock};
use reqwest::redirect::Policy;

pub(crate) use answer::{decode, read_all, refusal};
pub(crate) use caller::{Again, Body, Call, Caller, header, not_sent, trouble};

use crate::{Error, Pause, Program, RealPause};

/// How long and how much. The defaults are for real use; tests make them shorter.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Until a connection stands.
    pub connect: Duration,
    /// For one whole call of the account API, all attempts together.
    pub answer: Duration,
    /// Until a model request is answered at all. The server answers after 90 seconds in any case, with pings.
    pub first_byte: Duration,
    /// Without any byte in a model's answer. The server sends a ping every 15 seconds.
    pub silence: Duration,
    /// For one whole model's answer, however busy it is.
    pub whole_answer: Duration,
    /// After the last event of an answer, for the receipt.
    pub receipt: Duration,
    /// Without any byte in the live stream.
    pub live_silence: Duration,
    /// For one download.
    pub download: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(10),
            answer: Duration::from_secs(30),
            first_byte: Duration::from_secs(150),
            silence: Duration::from_secs(120),
            whole_answer: Duration::from_secs(60 * 60),
            receipt: Duration::from_secs(5),
            live_silence: Duration::from_secs(45),
            download: Duration::from_secs(15 * 60),
        }
    }
}

/// The connections of one program. Cheap to clone; everything else in this crate is built on one.
#[derive(Clone)]
pub struct Http(Arc<Inner>);

struct Inner {
    /// For addresses in the network: the system's proxy counts.
    outside: reqwest::Client,
    /// For this machine and the internal network: a proxy must never see it.
    near: reqwest::Client,
    limits: Limits,
    clock: SharedClock,
    pause: Arc<dyn Pause>,
    program: Program,
    version: String,
    /// The newest requests whose number the server has told us.
    seen: Mutex<VecDeque<Id<Req>>>,
}

/// As many as can fall into the time in which a lost request is looked for.
const REMEMBERED: usize = 256;

/// Makes an [`Http`] with other time limits, clock or waiting.
pub struct HttpBuilder {
    program: Program,
    version: String,
    limits: Limits,
    clock: SharedClock,
    pause: Arc<dyn Pause>,
}

impl HttpBuilder {
    #[must_use]
    pub fn limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    #[must_use]
    pub fn clock(mut self, clock: SharedClock) -> Self {
        self.clock = clock;
        self
    }

    #[must_use]
    pub fn pause(mut self, pause: Arc<dyn Pause>) -> Self {
        self.pause = pause;
        self
    }

    /// Prepares the connections.
    ///
    /// # Errors
    /// [`Error::Local`] when this computer has no root certificates.
    pub fn build(self) -> Result<Http, Error> {
        let make = |near: bool| {
            let mut builder = reqwest::Client::builder()
                .user_agent(self.program.user_agent(&self.version))
                // A sign-in must not travel to another address.
                .redirect(Policy::none())
                // What may be sent twice is decided in `caller`, not below it.
                .retry(reqwest::retry::never())
                .referer(false)
                .tcp_nodelay(true)
                .connect_timeout(self.limits.connect)
                .pool_idle_timeout(Duration::from_secs(60))
                .pool_max_idle_per_host(4);
            if near {
                builder = builder.no_proxy();
            }
            builder.build().map_err(|error| Error::Local(crate::one_line(&error.to_string())))
        };
        Ok(Http(Arc::new(Inner {
            outside: make(false)?,
            near: make(true)?,
            limits: self.limits,
            clock: self.clock,
            pause: self.pause,
            program: self.program,
            version: self.version,
            seen: Mutex::default(),
        })))
    }
}

impl Http {
    /// Connections for a program with this version, for example `1.2.0`.
    pub fn builder(program: Program, version: &str) -> HttpBuilder {
        HttpBuilder {
            program,
            version: version.to_owned(),
            limits: Limits::default(),
            clock: Arc::new(SystemClock),
            pause: Arc::new(RealPause),
        }
    }

    /// The program that owns the connections.
    pub fn program(&self) -> Program {
        self.0.program
    }

    /// The version of the program.
    pub fn version(&self) -> &str {
        &self.0.version
    }

    /// The time everything here goes by.
    pub fn clock(&self) -> SharedClock {
        self.0.clock.clone()
    }

    pub(crate) fn now(&self) -> Ms {
        Clock::now(self.0.clock.as_ref())
    }

    pub(crate) fn limits(&self) -> &Limits {
        &self.0.limits
    }

    pub(crate) async fn pause(&self, time: Duration) {
        self.0.pause.wait(time).await;
    }

    /// Remembers a request whose number is known, so that a lost one is not mistaken for it.
    pub(crate) fn saw(&self, request: Id<Req>) {
        let mut seen = self.0.seen.lock().unwrap_or_else(PoisonError::into_inner);
        if seen.len() == REMEMBERED {
            seen.pop_front();
        }
        seen.push_back(request);
    }

    pub(crate) fn has_seen(&self, request: Id<Req>) -> bool {
        self.0.seen.lock().unwrap_or_else(PoisonError::into_inner).contains(&request)
    }

    pub(crate) fn connections(&self, base: &Base) -> &reqwest::Client {
        if base.near { &self.0.near } else { &self.0.outside }
    }
}

/// Where requests go: scheme, host and port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Base {
    text: String,
    host: String,
    near: bool,
    /// The website whose pages an error may point to.
    site: Option<Origin>,
}

impl Base {
    /// A door of our server in the open network, which needs https.
    pub fn door(origin: &Origin, site: &Origin) -> Self {
        Self {
            text: origin.to_string(),
            host: origin.authority(),
            near: origin.is_this_machine(),
            site: Some(site.clone()),
        }
    }

    /// The internal listener, reached by the bot inside the container network. Plain http is usual there.
    ///
    /// # Errors
    /// [`Error::Wrong`] when the text is not an address without a path.
    pub fn inside(text: &str) -> Result<Self, Error> {
        let wrong = || Error::Wrong("Write the internal address as http://name:port.".to_owned());
        let url = url::Url::parse(text.trim()).map_err(|_| wrong())?;
        let host = url.host_str().ok_or_else(wrong)?;
        let plain = matches!(url.scheme(), "http" | "https") && url.path() == "/" && url.query().is_none();
        if !plain || !url.username().is_empty() || url.password().is_some() {
            return Err(wrong());
        }
        let host = url.port().map_or_else(|| host.to_owned(), |port| format!("{host}:{port}"));
        Ok(Self { text: format!("{}://{host}", url.scheme()), host, near: true, site: None })
    }

    /// The server that holds a file.
    pub(crate) fn files(url: &url::Url) -> Self {
        let host = url.host_str().unwrap_or_default();
        let near = matches!(host, "localhost" | "127.0.0.1" | "[::1]");
        let host = url.port().map_or_else(|| host.to_owned(), |port| format!("{host}:{port}"));
        Self { text: format!("{}://{host}", url.scheme()), host, near, site: None }
    }

    pub(crate) fn at(&self, path: &str) -> String {
        format!("{}{path}", self.text)
    }

    /// Host and port, for sentences.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The page, when it is on the website itself.
    pub(crate) fn own_page(&self, text: &str) -> Option<String> {
        let url = url::Url::parse(text).ok()?;
        let site = self.site.as_ref()?;
        (url.origin().ascii_serialization() == site.to_string()).then(|| url.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_internal_address_is_only_an_address() {
        assert_eq!(
            Base::inside("http://core-a:9091/").unwrap().at("/internal/ready"),
            "http://core-a:9091/internal/ready"
        );
        for bad in ["core-a:9091", "http://core-a/x", "http://u:p@core-a", "ftp://core-a", "http://core-a?x=1"] {
            assert!(Base::inside(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_page_is_only_a_page_of_the_site() {
        let site = Origin::parse("https://example.com").unwrap();
        let api = Origin::parse("https://api.example.com").unwrap();
        let base = Base::door(&api, &site);
        assert_eq!(base.own_page("https://example.com/app/keys").as_deref(), Some("https://example.com/app/keys"));
        for bad in [
            "https://example.com.evil.net/",
            "https://evil.net/",
            "http://example.com/",
            "https://example.com:444/",
            "javascript:alert(1)",
            "/app",
        ] {
            assert_eq!(base.own_page(bad), None, "{bad}");
        }
    }
}
