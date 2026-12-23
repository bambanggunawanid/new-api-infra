//! Sign-in with the browser on this machine: PKCE and a listener on 127.0.0.1 that lives only until the answer comes.

use std::time::Duration;

use blance_common::random_bytes;
use data_encoding::BASE64URL_NOPAD;
use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{Instant, timeout, timeout_at};

use super::{SignInError, Wish, caller, complete, form, oauth_code};
use crate::credentials::Credential;
use crate::http::Again;
use crate::{Error, Http, Site};

/// The customer may have to sign in, find a second factor and choose a cap.
const PATIENCE: Duration = Duration::from_secs(10 * 60);
/// For one request to the listener.
const ONE_VISIT: Duration = Duration::from_secs(5);
/// Browsers open spare connections, and other programs may knock too.
const MOST_VISITS_AT_ONCE: usize = 16;
const LARGEST_HEAD: usize = 8 * 1024;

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
        // The address was built here from a checked site, so it is an https page and never a file or a command.
        address.starts_with("http") && webbrowser::open(address).is_ok()
    }
}

/// A sign-in that waits for the browser.
pub struct Pending {
    listener: TcpListener,
    redirect: String,
    /// The page to open. Show it as well: the browser may not have opened.
    pub address: String,
    state: String,
    verifier: String,
    http: Http,
    site: Site,
}

/// Prepares a sign-in and starts to listen. Then open [`Pending::address`] and call [`Pending::finish`].
///
/// # Errors
/// [`SignInError::NoListener`]
pub async fn begin(http: &Http, site: &Site, wish: &Wish) -> Result<Pending, SignInError> {
    let trouble = |error: std::io::Error| SignInError::NoListener(crate::one_line(&error.to_string()));
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.map_err(trouble)?;
    let port = listener.local_addr().map_err(trouble)?.port();
    let redirect = format!("http://127.0.0.1:{port}/callback");
    let (state, verifier) = (random_text(), random_text());
    let challenge = BASE64URL_NOPAD.encode(&Sha256::digest(verifier.as_bytes()));
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("response_type", "code")
        .append_pair("client_id", http.program().client_id())
        .append_pair("redirect_uri", &redirect)
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", &state)
        .append_pair("scope", &wish.scope_text())
        .append_pair("device_name", &wish.device_name)
        .finish();
    let address = format!("{}?{query}", site.page(&site.oauth.authorize));
    Ok(Pending { listener, redirect, address, state, verifier, http: http.clone(), site: site.clone() })
}

/// 32 random bytes, as RFC 7636 asks.
fn random_text() -> String {
    BASE64URL_NOPAD.encode(&random_bytes::<32>())
}

impl Pending {
    /// Waits for the browser, ten minutes at most, and exchanges the code. Drop the future to give up.
    ///
    /// # Errors
    /// [`SignInError`]
    pub async fn finish(self) -> Result<Credential, SignInError> {
        let code = self.wait().await?;
        let fields = [
            ("grant_type", "authorization_code"),
            ("code", &*code),
            ("code_verifier", &*self.verifier),
            ("client_id", self.http.program().client_id()),
            ("redirect_uri", &*self.redirect),
        ];
        // A code that comes twice ends the device, so it goes out a second time only if no connection stood.
        let call = form(&self.site.oauth.token, &fields, Again::OnlyIfNotSent);
        match caller(&self.http, &self.site).send(&call).await {
            Ok(body) => complete(&self.http, &self.site, &body).await,
            Err(Error::Timeout(_) | Error::Broken(_)) => Err(SignInError::Spoiled),
            Err(error) if oauth_code(&error).is_some() => Err(SignInError::Spoiled),
            Err(error) => Err(error.into()),
        }
    }

    async fn wait(&self) -> Result<String, SignInError> {
        let until = Instant::now() + PATIENCE;
        let mut visits = FuturesUnordered::new();
        loop {
            let room = visits.len() < MOST_VISITS_AT_ONCE;
            let answer = tokio::select! {
                () = tokio::time::sleep_until(until) => return Err(SignInError::Expired),
                accepted = self.listener.accept(), if room => {
                    match accepted {
                        Ok((stream, _)) => visits.push(self.visit(stream)),
                        // Too many open files, for example. Do not spin.
                        Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
                    }
                    continue;
                }
                Some(answer) = visits.next() => answer,
            };
            match answer {
                Some(Answer::Code(code)) => return Ok(code),
                Some(Answer::Denied) => return Err(SignInError::Denied),
                None => {}
            }
        }
    }

    /// One request. Everything that is not the answer we wait for changes nothing.
    async fn visit(&self, mut stream: TcpStream) -> Option<Answer> {
        let head = timeout(ONE_VISIT, read_head(&mut stream)).await.ok()??;
        let answer = self.understand(&head);
        let (status, title, text) = match &answer {
            Some(Answer::Code(_)) => {
                ("200 OK", "Go back to the program", "It has your answer. You can close this window.")
            }
            Some(Answer::Denied) => ("200 OK", "Not signed in", "You refused. You can close this window."),
            None => ("404 Not Found", "Nothing here", "This address belongs to a sign-in that is waiting."),
        };
        let page = page(status, title, text);
        let _ = timeout_at(Instant::now() + ONE_VISIT, async {
            stream.write_all(page.as_bytes()).await?;
            stream.shutdown().await
        })
        .await;
        answer
    }

    fn understand(&self, head: &str) -> Option<Answer> {
        let mut lines = head.split("\r\n");
        let target = lines.next()?.strip_prefix("GET ")?.strip_suffix(" HTTP/1.1")?;
        let own_host = self.redirect.strip_prefix("http://")?.strip_suffix("/callback")?;
        // Another host means that a page on the web led the browser here under a name of its own.
        let hosts = lines.filter_map(|line| line.split_once(':')).filter(|(name, _)| name.eq_ignore_ascii_case("host"));
        if !hosts.map(|(_, value)| value.trim()).eq([own_host]) {
            return None;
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
}

async fn read_head(stream: &mut TcpStream) -> Option<String> {
    let mut head = Vec::with_capacity(1024);
    let mut piece = [0u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let count = stream.read(&mut piece).await.ok()?;
        if count == 0 || head.len() + count > LARGEST_HEAD {
            return None;
        }
        head.extend_from_slice(&piece[..count]);
    }
    String::from_utf8(head).ok()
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
