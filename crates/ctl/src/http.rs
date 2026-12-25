use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use blance_common::Ms;

use crate::trouble::{Result, Trouble};

/// The most that is read from one answer.
const MOST: usize = 8 * 1024 * 1024;

/// One request. Values of headers never appear in a message.
#[derive(Clone, Debug)]
pub struct Ask {
    pub post: bool,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub limit: Duration,
    /// Whether to go where the server points. Checks look at the first answer.
    pub follow: bool,
}

impl Ask {
    pub fn get(url: impl Into<String>) -> Self {
        Self {
            post: false,
            url: url.into(),
            headers: Vec::new(),
            body: Vec::new(),
            limit: Duration::from_secs(15),
            follow: false,
        }
    }

    pub fn post(url: impl Into<String>, kind: &str, body: impl Into<Vec<u8>>) -> Self {
        Self { post: true, body: body.into(), ..Self::get(url) }.header("content-type", kind)
    }

    #[must_use]
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }

    #[must_use]
    pub const fn within(mut self, limit: Duration) -> Self {
        self.limit = limit;
        self
    }

    #[must_use]
    pub const fn following(mut self) -> Self {
        self.follow = true;
        self
    }
}

/// The answer, with the moment at which each piece of the body arrived.
#[derive(Clone, Debug, Default)]
pub struct Answer {
    pub status: u16,
    /// Names in lower case.
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
    /// Milliseconds since the request, and the length of the body up to and including that piece.
    pub pieces: Vec<(u64, usize)>,
    /// When the certificate of the other side ends.
    pub certificate_until: Option<Ms>,
}

impl Answer {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn header(&self, name: &str) -> &str {
        self.headers.get(name).map_or("", String::as_str)
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap_or_default()
    }
}

/// Sends requests. An answer with an error status is an answer; only a missing answer is an error.
pub trait Http {
    fn send(&self, ask: &Ask) -> Result<Answer>;
}

/// The real client.
pub struct Client {
    runtime: tokio::runtime::Runtime,
    follow: reqwest::Client,
    stay: reqwest::Client,
}

impl Client {
    pub fn new() -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| Trouble::new(format!("cannot start the HTTP client: {error}")))?;
        let build = |policy| {
            reqwest::Client::builder()
                .redirect(policy)
                .connect_timeout(Duration::from_secs(10))
                .user_agent("blancectl")
                .tls_info(true)
                .build()
                .map_err(|error| Trouble::new(format!("cannot start the HTTP client: {error}")))
        };
        Ok(Self {
            follow: build(reqwest::redirect::Policy::limited(5))?,
            stay: build(reqwest::redirect::Policy::none())?,
            runtime,
        })
    }

    async fn fetch(&self, ask: &Ask) -> std::result::Result<Answer, reqwest::Error> {
        let start = Instant::now();
        let client = if ask.follow { &self.follow } else { &self.stay };
        let mut request = if ask.post { client.post(&ask.url).body(ask.body.clone()) } else { client.get(&ask.url) };
        for (name, value) in &ask.headers {
            request = request.header(name, value);
        }
        let mut reply = request.timeout(ask.limit).send().await?;
        let mut answer = Answer {
            status: reply.status().as_u16(),
            headers: reply
                .headers()
                .iter()
                .map(|(name, value)| (name.as_str().to_owned(), String::from_utf8_lossy(value.as_bytes()).into_owned()))
                .collect(),
            certificate_until: reply
                .extensions()
                .get::<reqwest::tls::TlsInfo>()
                .and_then(|info| certificate_end(info.peer_certificate()?)),
            ..Answer::default()
        };
        while let Some(piece) = reply.chunk().await? {
            let room = MOST.saturating_sub(answer.body.len()).min(piece.len());
            answer.body.extend_from_slice(&piece[..room]);
            let at = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
            answer.pieces.push((at, answer.body.len()));
            if room < piece.len() {
                break;
            }
        }
        Ok(answer)
    }
}

impl Http for Client {
    fn send(&self, ask: &Ask) -> Result<Answer> {
        self.runtime.block_on(self.fetch(ask)).map_err(|error| {
            // The address can hold a token (Telegram, heartbeat), so only its host is shown.
            let host = url::Url::parse(&ask.url).ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_default();
            let mut reason = error.without_url().to_string();
            if reason.is_empty() {
                "no answer".clone_into(&mut reason);
            }
            Trouble::new(format!("{host} did not answer: {reason}"))
        })
    }
}

/// Reads the end of the validity out of a certificate in DER form: `SEQUENCE { SEQUENCE { [0] version, serial, algorithm,
/// issuer, SEQUENCE { begin, end } …`.
fn certificate_end(der: &[u8]) -> Option<Ms> {
    let (_, certificate, _) = der_part(der)?;
    let (_, mut body, _) = der_part(certificate)?;
    let (kind, _, rest) = der_part(body)?;
    if kind == 0xa0 {
        body = rest;
    }
    for _ in ["serial", "algorithm", "issuer"] {
        body = der_part(body)?.2;
    }
    let (_, validity, _) = der_part(body)?;
    let (_, _, end) = der_part(validity)?;
    let (kind, text, _) = der_part(end)?;
    let text = std::str::from_utf8(text).ok()?;
    // UTCTime has two digits for the year and is used up to 2049.
    let text = if kind == 0x17 { format!("20{text}") } else { text.to_owned() };
    let part = |from: usize, to: usize| text.get(from..to);
    Ms::parse(&format!(
        "{}-{}-{}T{}:{}:{}Z",
        part(0, 4)?,
        part(4, 6)?,
        part(6, 8)?,
        part(8, 10)?,
        part(10, 12)?,
        part(12, 14)?
    ))
}

/// Kind, content and what follows.
fn der_part(der: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (kind, rest) = der.split_first()?;
    let (first, rest) = rest.split_first()?;
    let (length, rest) = if *first < 0x80 {
        (usize::from(*first), rest)
    } else {
        let count = usize::from(first & 0x7f);
        if count == 0 || count > 4 || rest.len() < count {
            return None;
        }
        let (digits, rest) = rest.split_at(count);
        (digits.iter().fold(0, |sum, digit| sum << 8 | usize::from(*digit)), rest)
    };
    (rest.len() >= length).then(|| (*kind, &rest[..length], &rest[length..]))
}

#[cfg(test)]
pub mod tests {
    use std::cell::RefCell;
    use std::io::{Read as _, Write as _};
    use std::rc::Rc;

    use super::*;

    type Rule = Box<dyn Fn(&Ask) -> Option<Result<Answer>>>;

    /// Answers from a list of rules and remembers what was asked.
    #[derive(Clone, Default)]
    pub struct FakeHttp {
        rules: Rc<RefCell<Vec<Rule>>>,
        pub asked: Rc<RefCell<Vec<Ask>>>,
    }

    impl FakeHttp {
        /// The newest rule that fits wins.
        pub fn on(&self, part: &str, status: u16, body: &str) {
            let (part, body) = (part.to_owned(), body.as_bytes().to_vec());
            self.rule(move |ask| {
                ask.url.contains(&part).then(|| Ok(Answer { status, body: body.clone(), ..Answer::default() }))
            });
        }

        pub fn rule(&self, rule: impl Fn(&Ask) -> Option<Result<Answer>> + 'static) {
            self.rules.borrow_mut().push(Box::new(rule));
        }
    }

    impl Http for FakeHttp {
        fn send(&self, ask: &Ask) -> Result<Answer> {
            self.asked.borrow_mut().push(ask.clone());
            let found = self.rules.borrow().iter().rev().find_map(|rule| rule(ask));
            found.unwrap_or_else(|| Err(Trouble::new("no answer")))
        }
    }

    #[test]
    fn pieces_of_an_answer_keep_their_time() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut peer, _) = listener.accept().unwrap();
            let mut seen = [0; 1024];
            let _ = peer.read(&mut seen).unwrap();
            peer.write_all(b"HTTP/1.1 418 x\r\nX-Kind: tea\r\nconnection: close\r\n\r\none").unwrap();
            peer.flush().unwrap();
            std::thread::sleep(Duration::from_millis(120));
            peer.write_all(b"two").unwrap();
        });
        let answer = Client::new().unwrap().send(&Ask::get(format!("http://{address}/"))).unwrap();
        server.join().unwrap();
        assert_eq!((answer.status, answer.text().as_str(), answer.header("x-kind")), (418, "onetwo", "tea"));
        assert!(answer.pieces.last().unwrap().0 >= answer.pieces[0].0 + 60, "{:?}", answer.pieces);
    }

    #[test]
    fn the_end_of_a_certificate_is_read() {
        let mut params = rcgen::CertificateParams::new(vec!["example.com".to_owned()]).unwrap();
        params.not_after = rcgen::date_time_ymd(2027, 3, 9);
        let certificate = params.self_signed(&rcgen::KeyPair::generate().unwrap()).unwrap();
        assert_eq!(certificate_end(certificate.der()), Ms::parse("2027-03-09T00:00:00Z"));
        for cut in 0..certificate.der().len() {
            let _ = certificate_end(&certificate.der()[..cut]);
        }
    }

    #[test]
    fn a_failure_shows_the_host_and_not_the_token_in_the_address() {
        let error = Client::new().unwrap().send(&Ask::get("http://127.0.0.1:1/bot123:hunter2/x")).unwrap_err();
        assert!(error.what.starts_with("127.0.0.1 did not answer"), "{error}");
        assert!(!error.to_string().contains("hunter2"));
    }
}
