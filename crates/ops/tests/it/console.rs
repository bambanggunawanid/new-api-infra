//! A console that runs, and people who use it.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::Request;
use axum::middleware::{Next, from_fn};
use blance_accounts::config::{MailWay, Testing};
use blance_accounts::operators::{By, OpsPeer};
use blance_accounts::{Accounts, Role};
use blance_common::{Clock as _, Env, Origin, Secret, Stop};
use blance_ops::{Config, Deps, routes};
use blance_pay::Pay;
use blance_relay::Relay;
use blance_relay::listen::{Limits, Listening};
use blance_testkit::pay::Till;
use blance_testkit::{MockOxapay, MockTripay, TestDb, authenticator_code, plain_client};
use blance_ui::{Assets, Source, check};
use reqwest::header::{COOKIE, LOCATION, SET_COOKIE};
use scraper::{Html, Selector};
use serde_json::json;
use tokio::net::TcpListener;

pub const PASSWORD: &str = "tembok hijau kereta malam";

/// Every page of a test begins with one of these.
pub struct Console {
    pub db: TestDb,
    pub accounts: Arc<Accounts>,
    pub pay: Arc<Pay>,
    pub tripay: MockTripay,
    pub oxapay: MockOxapay,
    pub url: String,
    /// It answers as long as this lives.
    _door: Listening,
}

/// An operator with a browser.
pub struct Person<'c> {
    pub console: &'c Console,
    pub name: String,
    secret: String,
    cookies: std::sync::Mutex<BTreeMap<String, String>>,
}

/// An answer, with the page in it.
pub struct Answer {
    pub status: u16,
    pub html: String,
    pub to: Option<String>,
    pub headers: reqwest::header::HeaderMap,
}

/// What a console may be asked for at its start.
#[derive(Default)]
pub struct Setup {
    pub mail: Option<MailWay>,
    pub settings: Vec<(&'static str, String)>,
    pub warnings: Vec<String>,
}

/// The proxy inside the private network says who comes. A test without its header is a program that is not our proxy.
async fn proxy(mut request: Request, next: Next) -> axum::response::Response {
    let headers = request.headers_mut();
    if !headers.contains_key("x-test-bare") {
        headers.entry("x-forwarded-for").or_insert_with(|| "100.64.0.9".parse().unwrap());
        headers.entry("tailscale-user-login").or_insert_with(|| "someone@example.com".parse().unwrap());
    }
    next.run(request).await
}

impl Console {
    pub async fn open() -> Self {
        Self::on(TestDb::new(), Setup::default()).await
    }

    pub async fn on(db: TestDb, setup: Setup) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let origin = |text: &str| Origin::parse(text).unwrap();
        let (site, api, ops) = (origin("https://example.com"), origin("https://api.example.com"), origin(&url));
        let mut config = blance_accounts::Config::new(site.clone(), api.clone(), ops.clone());
        config.breach_list = None;
        config.testing = Testing { may_be_local: true, roots: Vec::new() };
        config.answer_after = Duration::ZERO;
        config.ops_email = Some("ops@example.com".parse().unwrap());
        if let Some(mail) = setup.mail {
            config.mail = mail;
        }
        let accounts = Accounts::new(db.store.clone(), config);
        let (clock, start) = (db.clock.clone(), db.clock.now());
        let relay = blance_relay::Config::default().trusting_this_machine().with_skew(move || clock.now().since(start));
        let relay = Relay::new(relay, db.store.clone()).unwrap();
        relay.start().await.unwrap();
        let (tripay, oxapay) = (MockTripay::start().await, MockOxapay::start().await);
        for till in [&*tripay as &Till, &oxapay] {
            till.use_clock(Arc::new(db.clock.clone()));
        }
        let bases = json!({"tripay": tripay.base_url(), "oxapay": oxapay.base_url()}).to_string();
        let mut settings: Vec<(&str, String)> = [
            ("SITE_URL", "https://example.com"),
            ("PAY_PROVIDER", "tripay"),
            ("TRIPAY_MERCHANT_CODE", tripay.merchant_code()),
            ("TRIPAY_API_KEY", tripay.api_key()),
            ("TRIPAY_PRIVATE_KEY", tripay.private_key()),
            ("CRYPTO_ENABLED", "true"),
            ("OXAPAY_MERCHANT_KEY", oxapay.merchant_key()),
            ("PAY_TEST_BASE_URLS", &bases),
        ]
        .map(|(name, value)| (name, value.to_owned()))
        .to_vec();
        settings.retain(|(name, _)| !setup.settings.iter().any(|(changed, _)| changed == name));
        settings.extend(setup.settings);
        let config = blance_pay::Config::from_env(&Env::from_pairs(settings)).unwrap_or_else(|p| panic!("{p:?}"));
        let pay = Pay::new(blance_pay::Deps { store: db.store.clone(), config, stop: Stop::new() }).unwrap();
        let config =
            Config { ops, site, api, proxy: [127, 0, 0, 1].into(), bot_check: false, warnings: setup.warnings };
        // From the program itself: files that are read again for every page make a test slow. Pictures want the newest.
        let source = if std::env::var_os("LOOK").is_some() { Source::Disk } else { Source::Embedded };
        let deps = Deps {
            accounts: accounts.clone(),
            relay,
            pay: pay.clone(),
            assets: Arc::new(Assets::new(&[], source)),
            config,
            source,
        };
        let router = routes(deps).unwrap().layer(from_fn(proxy));
        let door = Listening::start(listener, router, Limits::default()).unwrap();
        Self { db, accounts, pay, tripay, oxapay, url, _door: door }
    }

    /// An operator who was invited, has set everything up and is signed in.
    pub async fn person(&self, name: &str, role: Role) -> Person<'_> {
        let peer = OpsPeer {
            ip: "100.64.0.9".to_owned(),
            login: Some("someone@example.com".to_owned()),
            user_agent: "test".to_owned(),
        };
        let invitation = self.accounts.invite_operator(By::host("root"), name.to_owned(), role).await.unwrap();
        let token = invitation.link.expose().split_once("t=").unwrap().1.to_owned();
        let password = Secret::new(PASSWORD.to_owned());
        let ticket = self.accounts.accept_invite(&token, password, &peer, false).await.unwrap();
        let secret = self.accounts.second_factor(&ticket).await.unwrap().secret.expose().clone();
        let code = authenticator_code(&secret, self.db.store.now());
        let (signed_in, _) = self.accounts.confirm_second_factor(&ticket, &code, &peer).await.unwrap();
        let person = Person { console: self, name: name.to_owned(), secret, cookies: std::sync::Mutex::default() };
        for cookie in &signed_in.set_cookies {
            person.keep(cookie.value());
        }
        person
    }

    pub async fn owner(&self) -> Person<'_> {
        self.person("ayu", Role::Owner).await
    }

    /// Somebody without a session.
    pub fn stranger(&self) -> Person<'_> {
        Person { console: self, name: String::new(), secret: String::new(), cookies: std::sync::Mutex::default() }
    }

    /// The newest lines of the operators' log, newest first.
    pub async fn log(&self) -> Vec<String> {
        self.db
            .read(|c| {
                assert_eq!(blance_accounts::verify_audit(c, None)?.0, None, "the log is whole");
                let mut statement = c.prepare("SELECT action FROM audit_log ORDER BY id DESC LIMIT 50")?;
                Ok(statement.query_map((), |r| r.get(0))?.collect::<Result<_, _>>()?)
            })
            .await
    }

    /// Runs one statement of the test itself.
    pub async fn count(&self, sql: &str) -> i64 {
        self.db.one(sql).await
    }
}

impl Person<'_> {
    fn keep(&self, set_cookie: &str) {
        let (name, value) = set_cookie.split(';').next().unwrap().split_once('=').unwrap();
        let mut cookies = self.cookies.lock().unwrap();
        if set_cookie.contains("Max-Age=0") {
            cookies.remove(name);
        } else {
            cookies.insert(name.to_owned(), value.to_owned());
        }
    }

    pub fn cookie(&self, name: &str) -> Option<String> {
        self.cookies.lock().unwrap().get(name).cloned()
    }

    fn header(&self) -> String {
        self.cookies.lock().unwrap().iter().map(|(n, v)| format!("{n}={v}")).collect::<Vec<_>>().join("; ")
    }

    pub async fn send(&self, request: reqwest::RequestBuilder) -> Answer {
        let answer = request.header(COOKIE, self.header()).send().await.unwrap();
        for cookie in answer.headers().get_all(SET_COOKIE) {
            self.keep(cookie.to_str().unwrap());
        }
        let text =
            |name| answer.headers().get(name).map(|v: &reqwest::header::HeaderValue| v.to_str().unwrap().to_owned());
        let (status, to, headers) = (answer.status().as_u16(), text(LOCATION), answer.headers().clone());
        let bytes = answer.bytes().await.unwrap();
        Answer { status, to, headers, html: String::from_utf8_lossy(&bytes).into_owned() }
    }

    pub async fn get(&self, path: &str) -> Answer {
        self.send(plain_client().get(format!("{}{path}", self.console.url))).await
    }

    /// A page that must be there and must keep the rules of every page.
    pub async fn page(&self, path: &str) -> Answer {
        let answer = self.get(path).await;
        assert_eq!(answer.status, 200, "{path}: {}", answer.words("h1"));
        answer.is_right(path);
        answer
    }

    /// Posts a form as a page of ours does: with the token, and with what the page is made from as it is now. A test that
    /// wants an older page brings its `shown` along.
    pub async fn post(&self, path: &str, fields: &[(&str, &str)]) -> Answer {
        let (token, shown) = (self.token().await, self.shown(path, fields).await);
        let mut all = vec![("_csrf", token.as_str())];
        all.extend(shown.iter().map(|(name, value)| (*name, value.as_str())));
        all.extend(fields);
        self.post_bare(path, &all).await
    }

    pub async fn post_bare(&self, path: &str, fields: &[(&str, &str)]) -> Answer {
        let request = plain_client().post(format!("{}{path}", self.console.url)).header("origin", &self.console.url);
        self.send(request.form(&fields.to_vec())).await
    }

    async fn shown(&self, path: &str, fields: &[(&str, &str)]) -> Vec<(&'static str, String)> {
        // The address of a payment has the form for its decision.
        let page = path.strip_suffix("/decide").unwrap_or(path);
        let names = if page == path { &["shown", "version", "newest"][..] } else { &["arrived"] };
        if fields.iter().any(|(given, _)| names.contains(given)) {
            return Vec::new();
        }
        let mut address = format!("{page}?");
        for (name, value) in fields {
            if matches!(*name, "scope" | "target" | "id" | "preset" | "by") {
                let value: String = url::form_urlencoded::byte_serialize(value.as_bytes()).collect();
                address += &format!("{name}={value}&");
            }
        }
        let page = self.get(address.trim_end_matches(['?', '&'])).await;
        let value = |name: &'static str| Some((name, page.attribute(&format!("main input[name={name}]"), "value")?));
        names.iter().filter_map(|name| value(name)).collect()
    }

    async fn token(&self) -> String {
        let page = self.get("/me").await;
        page.attribute("input[name=_csrf]", "value").unwrap_or_else(|| "none".to_owned())
    }

    /// The next code of the authenticator app. A code works once, so the clock moves on.
    pub fn code(&self) -> String {
        authenticator_code(&self.secret, self.console.db.later(Duration::from_secs(30)))
    }

    /// Goes through an action as a person does: the form, the review, the change. Returns the message on the next page.
    pub async fn act(&self, path: &str, fields: &[(&str, &str)]) -> String {
        self.page(path).await;
        self.act_from_form(path, fields).await
    }

    async fn act_from_form(&self, path: &str, fields: &[(&str, &str)]) -> String {
        let plain = path.split('?').next().unwrap();
        let form = self.get(path).await.form(fields);
        let review = self.send_form(plain, &form, "review").await;
        let answer = if review.status == 303 {
            review
        } else {
            // A page that needs nothing but a code answers the first post with the code missing.
            assert!(review.status == 200 || review.has("#code"), "{path}: {} {}", review.status, review.problems());
            review.is_right(path);
            let code = self.code();
            let done = review.form(&[fields, &[("code", code.as_str())]].concat());
            self.send_form(plain, &done, "do").await
        };
        assert_eq!(answer.status, 303, "{path}: {} {}", answer.words("h1"), answer.problems());
        self.page(answer.to.as_deref().unwrap()).await.words(".flash")
    }

    /// Sends a form that a page has shown, with this button.
    pub async fn send_form(&self, path: &str, form: &[(String, String)], go: &str) -> Answer {
        let once = blance_common::random_base62(22);
        let mut all: Vec<(&str, &str)> = form.iter().map(|(n, v)| (n.as_str(), v.as_str())).collect();
        all.retain(|(name, _)| *name != "go" && *name != "_once");
        all.extend([("go", go), ("_once", once.as_str())]);
        self.post(path, &all).await
    }

    /// Form, review where there is one, and the change, whatever comes of it.
    pub async fn through(&self, path: &str, fields: &[(&str, &str)], with_code: bool) -> Answer {
        let plain = path.split('?').next().unwrap();
        let page = self.get(path).await;
        let mut form = page.form(fields);
        if page.has("button[value=review]") {
            let review = self.send_form(plain, &form, "review").await;
            if review.status != 200 {
                return review;
            }
            form = review.form(fields);
        }
        form.push(("code".to_owned(), if with_code { self.code() } else { String::new() }));
        self.send_form(plain, &form, "do").await
    }

    /// The last step at once, as somebody does who knows the fields: with what the page says it is made from, if there is
    /// a page.
    pub async fn straight(&self, path: &str, fields: &[(&str, &str)], with_code: bool) -> Answer {
        let code = if with_code { self.code() } else { String::new() };
        let page = self.get(path).await;
        let mut form = page.form(&[fields, &[("code", code.as_str())]].concat());
        // Whoever gets no page still knows its address.
        let query = path.split_once('?').map_or("", |(_, query)| query);
        for (name, value) in url::form_urlencoded::parse(query.as_bytes()) {
            if !form.iter().any(|(known, _)| *known == name) {
                form.push((name.into_owned(), value.into_owned()));
            }
        }
        self.send_form(path.split('?').next().unwrap(), &form, "do").await
    }
}

impl Answer {
    fn doc(&self) -> Html {
        Html::parse_document(&self.html)
    }

    pub fn has(&self, css: &str) -> bool {
        self.doc().select(&Selector::parse(css).unwrap()).next().is_some()
    }

    pub fn count(&self, css: &str) -> usize {
        self.doc().select(&Selector::parse(css).unwrap()).count()
    }

    /// The visible words of everything that fits, with single spaces and ordinary ones.
    pub fn words(&self, css: &str) -> String {
        let doc = self.doc();
        let all: Vec<String> =
            doc.select(&Selector::parse(css).unwrap()).map(|e| e.text().collect::<Vec<_>>().join(" ")).collect();
        all.join(" ").replace(['\u{a0}', '\n'], " ").split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
    }

    pub fn attribute(&self, css: &str, name: &str) -> Option<String> {
        self.doc().select(&Selector::parse(css).unwrap()).next()?.attr(name).map(str::to_owned)
    }

    /// The page's own form as it stands there, with these fields filled in otherwise. The code is typed anew each time.
    pub fn form(&self, own: &[(&str, &str)]) -> Vec<(String, String)> {
        let doc = self.doc();
        let select = |css: &str| Selector::parse(css).unwrap();
        let mut out: Vec<(String, String)> = Vec::new();
        for e in doc.select(&select("main input, main textarea, main select")) {
            let Some(name) = e.attr("name") else { continue };
            if matches!(name, "_csrf" | "code") || own.iter().any(|(own, _)| *own == name) {
                continue;
            }
            let value = match e.value().name() {
                "textarea" => e.text().collect::<String>(),
                "select" => {
                    let chosen = select("option[selected]");
                    let first = select("option");
                    let option = e.select(&chosen).next().or_else(|| e.select(&first).next());
                    option.and_then(|o| o.attr("value")).unwrap_or_default().to_owned()
                }
                _ if matches!(e.attr("type"), Some("radio" | "checkbox")) && e.attr("checked").is_none() => continue,
                _ => e.attr("value").unwrap_or_default().to_owned(),
            };
            out.push((name.to_owned(), value));
        }
        out.extend(own.iter().map(|(n, v)| ((*n).to_owned(), (*v).to_owned())));
        out
    }

    /// Every sentence that says what is wrong.
    pub fn problems(&self) -> String {
        self.words(".error, [role=alert]")
    }

    /// Keeps the rules of `blance_ui::check`.
    pub fn is_right(&self, path: &str) {
        assert_eq!(check::page(&self.html), Vec::<String>::new(), "{path}");
    }
}
