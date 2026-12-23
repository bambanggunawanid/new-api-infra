//! Sign-in with the browser on this machine: PKCE and a listener on 127.0.0.1 that lives only until the answer comes.
//!
//! The command that opens a browser stands in the list of processes, which every user of the computer can read. So the
//! browser gets a link to the listener that works once, and the listener sends it on to the real address.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use blance_common::random_bytes;
use data_encoding::BASE64URL_NOPAD;
use futures_util::StreamExt;
use futures_util::future::{AbortHandle, Abortable};
use futures_util::stream::FuturesUnordered;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{Instant, timeout};

use super::{SignInError, Wish, caller, complete, form, neighbour, oauth_code};
use crate::credentials::Credential;
use crate::http::Again;
use crate::{Error, Http, Site};

/// The customer may have to sign in, find a second factor and choose a cap.
const PATIENCE: Duration = Duration::from_secs(10 * 60);
/// For one request to the listener.
const ONE_VISIT: Duration = Duration::from_secs(5);
/// Browsers open spare connections, and other programs may knock too.
const MOST_VISITS_AT_ONCE: usize = 16;
/// Cookies on 127.0.0.1 belong to all ports, so the browser may bring many that other programs have set.
const LARGEST_HEAD: usize = 64 * 1024;
/// Read and thrown away, so that the browser gets to see why it was too much.
const LARGEST_VISIT: usize = 1024 * 1024;

/// The code goes out at most so often while no answer comes back.
const TRIES: u32 = 3;
const PAUSE: Duration = Duration::from_millis(500);

/// Opens a page in the customer's browser. Tests read the address instead.
pub trait Opener: Send + Sync {
    /// `false`: there is no browser here.
    fn open(&self, address: &str) -> bool;
}

/// The browser of this system.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemBrowser;

impl Opener for SystemBrowser {
    fn open(&self, address: &str) -> bool {
        // The address was built here from a checked site, so it is a page and never a file or a command.
        address.starts_with("http") && webbrowser::open(address).is_ok()
    }
}

/// A sign-in that waits for the browser.
pub struct Pending {
    listener: TcpListener,
    port: u16,
    /// The page, to show when the browser did not open. Never give it to another program as an argument: that is what
    /// [`Pending::open`] is for.
    pub address: String,
    /// The path that leads to the page, once.
    link: String,
    link_used: AtomicBool,
    state: String,
    verifier: String,
    http: Http,
    site: Site,
}

/// Prepares a sign-in and starts to listen. Then call [`Pending::open`] and [`Pending::finish`].
///
/// # Errors
/// [`SignInError::NoListener`]
pub async fn begin(http: &Http, site: &Site, wish: &Wish) -> Result<Pending, SignInError> {
    let trouble = |error: std::io::Error| SignInError::NoListener(crate::one_line(&error.to_string()));
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.map_err(trouble)?;
    let port = listener.local_addr().map_err(trouble)?.port();
    let (state, verifier) = (random_text(), random_text());
    let challenge = BASE64URL_NOPAD.encode(&Sha256::digest(verifier.as_bytes()));
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("response_type", "code")
        .append_pair("client_id", http.program().client_id())
        .append_pair("redirect_uri", &redirect(port))
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", &state)
        .append_pair("scope", &wish.scope_text())
        .append_pair("device_name", &wish.device_name)
        .finish();
    Ok(Pending {
        listener,
        port,
        address: format!("{}?{query}", site.page(&site.oauth.authorize)),
        link: format!("/open/{}", random_text()),
        link_used: AtomicBool::new(false),
        state,
        verifier,
        http: http.clone(),
        site: site.clone(),
    })
}

/// 32 random bytes, as RFC 7636 asks.
fn random_text() -> String {
    BASE64URL_NOPAD.encode(&random_bytes::<32>())
}

fn redirect(port: u16) -> String {
    format!("http://127.0.0.1:{port}/callback")
}

impl Pending {
    /// Opens the page in the browser. `false`: there is none here, so show [`Pending::address`].
    ///
    /// What the browser is given works once and holds nothing of the sign-in. It is answered while [`Pending::finish`]
    /// runs.
    pub fn open(&self, opener: &dyn Opener) -> bool {
        opener.open(&format!("http://127.0.0.1:{}{}", self.port, self.link))
    }

    /// Waits for the browser, ten minutes at most, and exchanges the code. Drop the future to give up.
    ///
    /// # Errors
    /// [`SignInError`]
    pub async fn finish(self) -> Result<Credential, SignInError> {
        let code = self.wait().await?;
        let redirect = redirect(self.port);
        let fields = [
            ("grant_type", "authorization_code"),
            ("code", &*code),
            ("code_verifier", &*self.verifier),
            ("client_id", self.http.program().client_id()),
            ("redirect_uri", &*redirect),
        ];
        let call = form(&self.site.oauth.token, &fields, Again::OnlyIfNotSent);
        let caller = caller(&self.http, &self.site);
        let (mut tries, mut was_lost) = (1, false);
        loop {
            let error = match caller.send(&call).await {
                Ok(body) => return complete(&self.http, &self.site, &body).await,
                Err(error) => error,
            };
            // Without an answer the server may have made a device and a key that nobody holds. A code that comes twice ends
            // both (60-clients.md 7.3). If the first one never arrived, this one is the first, and signs in.
            let is_lost = matches!(error, Error::Timeout(_) | Error::Broken(_));
            was_lost |= is_lost;
            if tries < TRIES && (is_lost || error.refused().is_some_and(|refused| refused.can_retry())) {
                tries += 1;
                self.http.pause(PAUSE).await;
                continue;
            }
            return Err(if was_lost || oauth_code(&error).is_some() { SignInError::Spoiled } else { error.into() });
        }
    }

    async fn wait(&self) -> Result<String, SignInError> {
        let until = Instant::now() + PATIENCE;
        let mut visits = FuturesUnordered::new();
        // Of every visitor, the oldest first: whether it has said anything, and how to send it away.
        let mut places: VecDeque<(Arc<AtomicBool>, AbortHandle)> = VecDeque::new();
        loop {
            places.retain(|(_, handle)| !handle.is_aborted());
            if places.len() >= MOST_VISITS_AT_ONCE
                && let Some((_, handle)) = places.iter().find(|(spoke, _)| !spoke.load(Ordering::Relaxed))
            {
                // Silent connections must not keep the browser out.
                handle.abort();
                continue;
            }
            let room = places.len() < MOST_VISITS_AT_ONCE;
            let answer = tokio::select! {
                () = tokio::time::sleep_until(until) => return Err(SignInError::Expired),
                accepted = self.listener.accept(), if room => {
                    match accepted {
                        Ok((stream, peer)) => {
                            let spoke = Arc::new(AtomicBool::new(false));
                            let (handle, registration) = AbortHandle::new_pair();
                            places.push_back((spoke.clone(), handle.clone()));
                            visits.push(Abortable::new(async move {
                                let answer = self.visit(stream, peer, &spoke).await;
                                // Gives the place back.
                                handle.abort();
                                answer
                            }, registration));
                        }
                        // Too many open files, for example. Do not spin.
                        Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
                    }
                    continue;
                }
                Some(answer) = visits.next() => answer.ok().flatten(),
            };
            match answer {
                Some(Answer::Code(code)) => return Ok(code),
                Some(Answer::Denied) => return Err(SignInError::Denied),
                Some(Answer::Page) | None => {}
            }
        }
    }

    /// One request. Everything that is not the answer we wait for changes nothing.
    async fn visit(&self, mut stream: TcpStream, peer: SocketAddr, spoke: &AtomicBool) -> Option<Answer> {
        if neighbour::is_somebody_else(peer.port(), self.port).await {
            return None;
        }
        let head = timeout(ONE_VISIT, read_head(&mut stream, spoke)).await.ok()??;
        let answer = match &head {
            Head::Whole(head) => self.understand(head),
            Head::TooLarge => None,
        };
        let page = match (&answer, &head) {
            (Some(Answer::Code(_)), _) => {
                page("200 OK", "Go back to the program", "It has your answer. You can close this window.")
            }
            (Some(Answer::Denied), _) => page("200 OK", "Not signed in", "You refused. You can close this window."),
            (Some(Answer::Page), _) => format!(
                "HTTP/1.1 303 See Other\r\nlocation: {}\r\ncontent-length: 0\r\nconnection: close\r\n\
                 cache-control: no-store\r\nreferrer-policy: no-referrer\r\n\r\n",
                self.address
            ),
            (None, Head::Whole(_)) => {
                page("404 Not Found", "Nothing here", "This address belongs to a sign-in that is waiting.")
            }
            (None, Head::TooLarge) => page(
                "431 Request Header Fields Too Large",
                "Too many cookies",
                "Your browser keeps too many cookies for 127.0.0.1. Delete them, then start the sign-in again.",
            ),
        };
        let _ = timeout(ONE_VISIT, async {
            stream.write_all(page.as_bytes()).await?;
            stream.shutdown().await
        })
        .await;
        answer
    }

    fn understand(&self, head: &str) -> Option<Answer> {
        let mut lines = head.split("\r\n");
        let target = lines.next()?.strip_prefix("GET ")?.strip_suffix(" HTTP/1.1")?;
        // Another host means that a page on the web led the browser here under a name of its own.
        let hosts = lines.filter_map(|line| line.split_once(':')).filter(|(name, _)| name.eq_ignore_ascii_case("host"));
        if !hosts.map(|(_, value)| value.trim()).eq([format!("127.0.0.1:{}", self.port)]) {
            return None;
        }
        if bool::from(target.as_bytes().ct_eq(self.link.as_bytes())) {
            // Once: whoever finds the link later in a list of processes or a history gets nothing.
            return (!self.link_used.swap(true, Ordering::Relaxed)).then_some(Answer::Page);
        }
        let query = target.strip_prefix("/callback?")?;
        let field = |wanted: &str| {
            let mut found = url::form_urlencoded::parse(query.as_bytes()).filter(|(name, _)| name == wanted);
            found.next().filter(|_| found.next().is_none()).map(|(_, value)| value.into_owned())
        };
        // Without our own state it is not an answer to us, whatever else it says.
        if !bool::from(field("state")?.as_bytes().ct_eq(self.state.as_bytes())) {
            return None;
        }
        if field("error").is_some() {
            return Some(Answer::Denied);
        }
        field("code").filter(|code| crate::text::is_plain_token(code)).map(Answer::Code)
    }
}

enum Answer {
    Code(String),
    Denied,
    /// The browser was sent on to the page.
    Page,
}

enum Head {
    Whole(String),
    TooLarge,
}

async fn read_head(stream: &mut TcpStream, spoke: &AtomicBool) -> Option<Head> {
    const END: &[u8] = b"\r\n\r\n";
    let mut head = Vec::with_capacity(1024);
    let mut piece = [0u8; 4096];
    let mut read = 0;
    loop {
        let count = stream.read(&mut piece).await.ok()?;
        read += count;
        if count == 0 || read > LARGEST_VISIT {
            return None;
        }
        spoke.store(true, Ordering::Relaxed);
        if read > LARGEST_HEAD {
            // Only the end is still looked for.
            head.drain(..head.len().saturating_sub(END.len()));
        }
        let from = head.len().saturating_sub(END.len());
        head.extend_from_slice(&piece[..count]);
        if head[from..].windows(END.len()).any(|w| w == END) {
            break;
        }
    }
    if read > LARGEST_HEAD { Some(Head::TooLarge) } else { String::from_utf8(head).ok().map(Head::Whole) }
}

/// A page without anything from outside. The address with the code must not go anywhere.
fn page(status: &str, title: &str, text: &str) -> String {
    let body = format!(
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\">\
         <title>{title}</title><body style=\"font:18px/1.5 system-ui,sans-serif;margin:15vh auto;max-width:28em;padding:0 1em\">\
         <h1 style=\"font-size:24px\">{title}</h1><p>{text}</p>"
    );
    format!(
        "HTTP/1.1 {status}\r\ncontent-type: text/html; charset=utf-8\r\ncontent-length: {}\r\nconnection: close\r\n\
         cache-control: no-store\r\nreferrer-policy: no-referrer\r\nx-content-type-options: nosniff\r\n\
         content-security-policy: default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'\r\n\r\n{body}",
        body.len()
    )
}
