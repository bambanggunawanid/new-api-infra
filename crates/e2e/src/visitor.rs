use std::collections::BTreeMap;

use http::{HeaderMap, Method, header};
use reqwest::Client;
use scraper::{ElementRef, Html, Selector};

use crate::people::{PASSWORD, Person};

/// A visitor who keeps cookies and sends forms as a browser does, only faster and without scripts.
#[derive(Clone)]
pub struct Visitor {
    client: Client,
    origin: String,
    pub cookies: BTreeMap<String, String>,
    /// More headers for every request: `x-test-ip`, `x-test-country`.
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
    pub path: String,
}

impl Visitor {
    /// Somebody at this address of a website, for example that of one server without the edge.
    pub fn at(origin: &str) -> Self {
        let client = Client::builder().tls_certs_only([]).no_proxy().redirect(reqwest::redirect::Policy::none());
        Self::with(client.build().unwrap(), origin)
    }

    /// The same with a client that knows another way to the website. It must not follow redirects.
    pub fn with(client: Client, origin: &str) -> Self {
        Self {
            client,
            origin: origin.to_owned(),
            cookies: BTreeMap::new(),
            headers: vec![("user-agent", "Mozilla/5.0 (X11; Linux x86_64; rv:146.0) Firefox/146.0".to_owned())],
            page: String::new(),
        }
    }

    /// Signs in with the page for it.
    pub async fn sign_in(&mut self, person: &Person) {
        self.get("/login").await;
        let got = self.send("/login", &[("login", &person.name), ("password", PASSWORD)]).await;
        assert_eq!(got.status, 303, "{} can sign in: {}", person.name, got.words());
    }

    /// Opens an address without following a redirect.
    pub async fn get(&mut self, path: &str) -> Got {
        let got = self.ask(Method::GET, path, &[], None).await;
        if got.status == 200 {
            self.page.clone_from(&got.body);
        }
        got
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

    /// The body that [`Visitor::send`] would send.
    pub fn form(&self, action: &str, fields: &[(&str, &str)]) -> String {
        let page = Html::parse_document(&self.page);
        let forms = Selector::parse("form").unwrap();
        let form = page.select(&forms).find(|form| {
            // A form may lead back to a part of its page.
            form.attr("action").and_then(|own| own.split('#').next()) == Some(action)
        });
        let form = form.unwrap_or_else(|| {
            panic!("there is no form to {action} on this page: {}", page.root_element().text().collect::<String>())
        });
        let mut values = values_of(form);
        values.retain(|(own, _)| !fields.iter().any(|(name, _)| own == name));
        values.extend(fields.iter().filter(|(_, v)| !v.is_empty()).map(|(n, v)| ((*n).to_owned(), (*v).to_owned())));
        url::form_urlencoded::Serializer::new(String::new()).extend_pairs(values).finish()
    }

    /// The token of the forms on the open page.
    #[track_caller]
    pub fn token(&self) -> String {
        let page = Html::parse_document(&self.page);
        let field =
            page.select(&Selector::parse("input[name=_csrf]").unwrap()).next().expect("a form on the open page");
        field.attr("value").unwrap().to_owned()
    }

    /// Sends any body as a form of our own page.
    pub async fn post(&mut self, path: &str, body: &str) -> Got {
        let kind = "application/x-www-form-urlencoded".to_owned();
        let own = [("origin", self.origin.clone()), ("sec-fetch-site", "same-origin".into()), ("content-type", kind)];
        let got = self.ask(Method::POST, path, &own, Some(body)).await;
        if got.status == 200 || got.status == 422 {
            self.page.clone_from(&got.body);
        }
        got
    }

    /// Any request.
    pub async fn ask(&mut self, method: Method, path: &str, headers: &[(&str, String)], body: Option<&str>) -> Got {
        let path = path.strip_prefix(&self.origin).unwrap_or(path).to_owned();
        let mut request = self.client.request(method, format!("{}{path}", self.origin));
        for (name, value) in &self.headers {
            request = request.header(*name, value);
        }
        for (name, value) in headers {
            request = request.header(*name, value);
        }
        if !self.cookies.is_empty() {
            let all: Vec<String> = self.cookies.iter().map(|(name, value)| format!("{name}={value}")).collect();
            request = request.header(header::COOKIE, all.join("; "));
        }
        let response = request.body(body.unwrap_or_default().to_owned()).send().await.unwrap();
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
        Got { status, headers, body: response.text().await.unwrap(), path }
    }
}

fn values_of(form: ElementRef<'_>) -> Vec<(String, String)> {
    let fields = Selector::parse("input,select,textarea").unwrap();
    let options = Selector::parse("option").unwrap();
    let mut out = Vec::new();
    for field in form.select(&fields) {
        let Some(name) = field.attr("name") else { continue };
        let value = match (field.value().name(), field.attr("type").unwrap_or("text")) {
            ("input", "checkbox" | "radio") if field.attr("checked").is_none() => continue,
            ("select", _) => {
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
        text.split_whitespace().collect::<Vec<_>>().join(" ")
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
}
