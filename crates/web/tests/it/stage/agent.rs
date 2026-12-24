//! A visitor who keeps cookies and sends forms as a browser does, only faster.

use std::collections::BTreeMap;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, header};
use http_body_util::BodyExt as _;
use scraper::{ElementRef, Html, Selector};
use tower::ServiceExt as _;

/// One visitor.
#[derive(Clone)]
pub struct Agent {
    router: Router,
    origin: String,
    pub cookies: BTreeMap<String, String>,
    /// More headers for every request: `x-real-ip`, `cf-ipcountry`, `user-agent`.
    pub headers: Vec<(&'static str, String)>,
    /// The page that is open, from which forms are sent.
    pub page: String,
}

/// An answer, read to its end.
#[derive(Clone, Debug)]
pub struct Got {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: String,
    /// Where it came from.
    pub path: String,
}

impl Agent {
    pub(super) fn new(router: Router, origin: &str) -> Self {
        let headers = vec![("user-agent", "Mozilla/5.0 (X11; Linux x86_64; rv:146.0) Firefox/146.0".to_owned())];
        Self { router, origin: origin.to_owned(), cookies: BTreeMap::new(), headers, page: String::new() }
    }

    /// Opens an address without following a redirect.
    pub async fn get(&mut self, path: &str) -> Got {
        let got = self.ask(Method::GET, path, &[], None).await;
        if got.status == 200 {
            self.page.clone_from(&got.body);
        }
        got
    }

    /// Opens an address and goes where it leads.
    pub async fn open(&mut self, path: &str) -> Got {
        let got = self.get(path).await;
        self.follow(got).await
    }

    /// Goes where an answer leads.
    pub async fn follow(&mut self, mut got: Got) -> Got {
        for _ in 0..8 {
            if !matches!(got.status, 301 | 302 | 303 | 307 | 308) {
                return got;
            }
            let to = got.header("location").to_owned();
            got = self.get(&to).await;
        }
        panic!("a circle of redirects at {}", got.path);
    }

    /// Fills in and sends the form of the open page that goes to `action`. What is not named keeps the value it has on the
    /// page, and so do the tokens. An empty value leaves a box or a choice out.
    pub async fn send(&mut self, action: &str, fields: &[(&str, &str)]) -> Got {
        let body = self.form(action, fields);
        self.post(action, &body).await
    }

    /// The body that [`Agent::send`] would send.
    pub fn form(&self, action: &str, fields: &[(&str, &str)]) -> String {
        let page = Html::parse_document(&self.page);
        let forms = Selector::parse("form").unwrap();
        let form = page.select(&forms).find(|form| form.attr("action") == Some(action));
        let form = form.unwrap_or_else(|| panic!("there is no form to {action} on this page:\n{}", self.page));
        let mut values = values_of(form);
        for (name, _) in fields {
            values.retain(|(own, _)| own != name);
        }
        values.extend(fields.iter().filter(|(_, v)| !v.is_empty()).map(|(n, v)| ((*n).to_owned(), (*v).to_owned())));
        url::form_urlencoded::Serializer::new(String::new()).extend_pairs(values).finish()
    }

    /// Sends any body as a form of our own page.
    pub async fn post(&mut self, path: &str, body: &str) -> Got {
        let kind = "application/x-www-form-urlencoded".to_owned();
        let headers =
            [("origin", self.origin.clone()), ("sec-fetch-site", "same-origin".into()), ("content-type", kind)];
        let got = self.ask(Method::POST, path, &headers, Some(body)).await;
        if got.status == 200 || got.status == 422 {
            self.page.clone_from(&got.body);
        }
        got
    }

    /// Opens a live stream.
    pub async fn listen(&self, path: &str) -> Ear {
        let mut request = Request::builder().uri(path);
        for (name, value) in &self.headers {
            request = request.header(*name, value);
        }
        let request =
            request.header(header::COOKIE, &self.cookie_header()[header::COOKIE]).body(Body::empty()).unwrap();
        let response = self.router.clone().oneshot(request).await.unwrap();
        let (status, headers) = (response.status().as_u16(), response.headers().clone());
        Ear { status, headers, body: response.into_body(), text: String::new() }
    }

    /// The cookies as a browser sends them, for functions of the accounts.
    pub fn cookie_header(&self) -> HeaderMap {
        let all: Vec<String> = self.cookies.iter().map(|(name, value)| format!("{name}={value}")).collect();
        HeaderMap::from_iter([(header::COOKIE, all.join("; ").parse().unwrap())])
    }

    /// Any request.
    pub async fn ask(&mut self, method: Method, path: &str, headers: &[(&str, String)], body: Option<&str>) -> Got {
        let path = path.strip_prefix(&self.origin).unwrap_or(path);
        let mut request = Request::builder().method(method).uri(path);
        for (name, value) in self.headers.iter().map(|(n, v)| (*n, v)).chain(headers.iter().map(|(n, v)| (*n, v))) {
            request = request.header(name, value);
        }
        if !self.cookies.is_empty() {
            request = request.header(header::COOKIE, &self.cookie_header()[header::COOKIE]);
        }
        let request = request.body(Body::from(body.unwrap_or_default().to_owned())).unwrap();
        let response = self.router.clone().oneshot(request).await.unwrap();
        let (status, headers) = (response.status().as_u16(), response.headers().clone());
        for cookie in headers.get_all(header::SET_COOKIE) {
            let line = cookie.to_str().unwrap();
            let (name, value) = line.split(';').next().unwrap().split_once('=').unwrap();
            if value.is_empty() || line.contains("Max-Age=0") {
                self.cookies.remove(name);
            } else {
                self.cookies.insert(name.to_owned(), value.to_owned());
            }
        }
        // A live stream has no end: its first words are enough here.
        let mut body = response.into_body();
        let body = if path.starts_with("/app/live") {
            body.frame().await.and_then(|frame| frame.unwrap().into_data().ok()).unwrap_or_default()
        } else {
            body.collect().await.unwrap().to_bytes()
        };
        Got { status, headers, body: String::from_utf8_lossy(&body).into_owned(), path: path.to_owned() }
    }
}

/// An open live stream.
pub struct Ear {
    pub status: u16,
    pub headers: HeaderMap,
    body: Body,
    text: String,
}

impl Ear {
    /// The next event: its name and its data. `None`: the stream has ended. Ends the test after ten seconds.
    pub async fn next(&mut self) -> Option<(String, String)> {
        loop {
            if let Some((block, rest)) = self.text.split_once("\n\n") {
                let (block, rest) = (block.to_owned(), rest.to_owned());
                self.text = rest;
                let of = |name: &str| -> Vec<String> {
                    block.lines().filter_map(|line| line.strip_prefix(name)).map(str::to_owned).collect()
                };
                if let Some(name) = of("event: ").pop() {
                    return Some((name, of("data: ").join("\n")));
                }
                continue;
            }
            let frame = tokio::time::timeout(std::time::Duration::from_secs(10), self.body.frame()).await;
            let frame = frame.unwrap_or_else(|_| panic!("the live stream says nothing"))?.unwrap();
            self.text.push_str(std::str::from_utf8(frame.data_ref().unwrap()).unwrap());
        }
    }

    /// The data of the next event with this name; others are passed over.
    pub async fn hear(&mut self, name: &str) -> String {
        loop {
            let (heard, data) = self.next().await.unwrap_or_else(|| panic!("the stream ended before {name}"));
            if heard == name {
                return data;
            }
        }
    }
}

fn values_of(form: ElementRef<'_>) -> Vec<(String, String)> {
    let fields = Selector::parse("input,select,textarea,button").unwrap();
    let mut out = Vec::new();
    for field in form.select(&fields) {
        let Some(name) = field.attr("name") else { continue };
        let value = match (field.value().name(), field.attr("type").unwrap_or("text")) {
            ("input", "checkbox" | "radio") if field.attr("checked").is_none() => continue,
            ("button", _) => continue,
            ("select", _) => {
                let options = Selector::parse("option").unwrap();
                let chosen = field.select(&options).find(|option| option.attr("selected").is_some());
                let chosen = chosen.or_else(|| field.select(&options).next());
                chosen.and_then(|option| option.attr("value")).unwrap_or_default().to_owned()
            }
            ("textarea", _) => field.text().collect(),
            _ => field.attr("value").unwrap_or_default().to_owned(),
        };
        out.push((name.to_owned(), value));
    }
    out
}

impl Got {
    pub fn header(&self, name: &str) -> &str {
        self.headers.get(name).map_or("", |value| value.to_str().unwrap())
    }

    /// Where a redirect leads. Ends the test when it is none.
    #[track_caller]
    pub fn leads_to(&self) -> &str {
        assert_eq!(self.status, 303, "{} should lead on:\n{}", self.path, self.words());
        self.header("location")
    }

    /// The words of the page, with one space between them.
    pub fn words(&self) -> String {
        self.text("body")
    }

    /// The words inside the first element that matches.
    pub fn text(&self, selector: &str) -> String {
        let page = Html::parse_document(&self.body);
        let found = page.select(&Selector::parse(selector).unwrap()).next();
        let text: String = found.map(|element| element.text().collect()).unwrap_or_default();
        text.split([' ', '\n', '\t']).filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ")
    }

    /// The same with plain spaces also inside amounts and dates.
    pub fn says(&self, selector: &str) -> String {
        self.text(selector).replace('\u{a0}', " ")
    }

    /// An attribute of the first element that matches.
    pub fn attr(&self, selector: &str, name: &str) -> Option<String> {
        let page = Html::parse_document(&self.body);
        let found = page.select(&Selector::parse(selector).unwrap()).next();
        found.and_then(|element| element.attr(name)).map(str::to_owned)
    }

    pub fn count(&self, selector: &str) -> usize {
        Html::parse_document(&self.body).select(&Selector::parse(selector).unwrap()).count()
    }

    /// Ends the test when the page breaks a rule that every page has to keep.
    #[track_caller]
    pub fn keeps_the_rules(&self) {
        // The stand-in of the payment company has no https.
        let mut wrong = blance_ui::check::page(&self.body);
        wrong.retain(|says| !says.contains("leads to \"http://127.0.0.1:"));
        assert!(wrong.is_empty(), "{}: {wrong:#?}", self.path);
    }

    /// The sentence at a field that is wrong.
    pub fn error(&self, field: &str) -> String {
        self.text(&format!("#{field}-error"))
    }
}
