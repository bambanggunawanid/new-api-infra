//! The handle of this crate, and what every page does the same way: who looks, which words, which headers.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use axum::body::Body;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use blance_accounts::Customer;
use blance_common::{Country, Job, Network, random_base62};
use blance_pay::{Pay, PayOptions, Visitor};
use blance_store::Store;
use blance_ui::{Assets, Engine, Page, Person, RenderError, Source, headers};
use serde::Serialize;
use tokio::sync::OnceCell;

use crate::config::Config;
use crate::docs::{Book, Change, changes};
use crate::downloads::Downloads;
use crate::facts::{Doors, Facts, From, Released};
use crate::offer::listed;
use crate::texts::TextError;
use crate::visitor::{self, Door, Seen};
use crate::{Around, TEMPLATES, Trouble};

/// What this crate needs.
pub struct Deps {
    pub store: Store,
    pub pay: Arc<Pay>,
    pub door: Arc<dyn Door>,
    /// Made with [`crate::STATIC`] among its files.
    pub assets: Arc<Assets>,
    pub config: Config,
}

/// The public pages. One in a process.
pub struct Site {
    pub(crate) config: Config,
    pub(crate) store: Store,
    pub(crate) pay: Arc<Pay>,
    pub(crate) door: Arc<dyn Door>,
    pub(crate) downloads: Downloads,
    /// The picture for link previews. Drawing it takes a moment, so it is drawn once.
    pub(crate) preview: OnceCell<axum::body::Bytes>,
    pub(crate) touch_icon: OnceCell<axum::body::Bytes>,
    assets: Arc<Assets>,
    engine: Mutex<Option<(blance_ui::Site, Arc<Engine>)>>,
    books: Mutex<VecDeque<Kept>>,
    /// One makes a book; whoever needs the same one waits for it.
    making: tokio::sync::Mutex<()>,
}

/// A book and what it was made of.
struct Kept {
    facts: Arc<Facts>,
    changes: Vec<Change>,
    book: Arc<Book>,
}

/// Prices and settings change rarely, and there are few kinds of visitors.
const MOST_BOOKS: usize = 8;

/// Why a page of ours could not be made.
#[derive(Debug, thiserror::Error)]
pub(crate) enum SiteError {
    #[error(transparent)]
    Render(#[from] RenderError),
    #[error(transparent)]
    Text(#[from] TextError),
    #[error("a task ended early")]
    Task,
}

impl Site {
    pub fn new(deps: Deps) -> Arc<Self> {
        let Deps { store, pay, door, assets, config } = deps;
        Arc::new(Self {
            downloads: Downloads::new(&config),
            config,
            store,
            pay,
            door,
            assets,
            preview: OnceCell::new(),
            touch_icon: OnceCell::new(),
            engine: Mutex::default(),
            books: Mutex::default(),
            making: tokio::sync::Mutex::default(),
        })
    }

    /// Reads the list of downloads every ten minutes, on every server.
    pub fn jobs(self: &Arc<Self>) -> Vec<Job> {
        vec![self.downloads.job(Arc::clone(self))]
    }

    /// Asks for the newest list of downloads now.
    ///
    /// # Errors
    /// It cannot be loaded, or is not one of ours. The list that is already known stays.
    pub async fn read_downloads(&self) -> Result<(), crate::ReleaseError> {
        self.downloads.renew(&self.store).await
    }

    /// What the owner still has to do before every page can be published, in words.
    pub fn unfinished(&self) -> Vec<String> {
        let settings = self.store.settings();
        let mut out = Vec::new();
        if !settings.operator.is_complete() {
            out.push("The terms and the privacy policy are closed until company, address, registration and privacy contact are set.".to_owned());
        }
        if settings.brand.support_email.is_empty() {
            out.push("The pages have no address for questions: set brand.support_email.".to_owned());
        }
        let open = Doors { sign_up: true, pay: true };
        let facts = self.facts_in(None, open, Released { cli: true, desktop: true, telegram: true });
        out.extend(
            crate::legal::drafts(&facts)
                .into_iter()
                .map(|title| format!("{title}: a text waits for a decision of the owner.")),
        );
        out.extend(
            crate::docs::drafts(&facts)
                .into_iter()
                .map(|title| format!("Docs, {title}: a text waits for a decision of the owner.")),
        );
        out
    }

    /// The words of today for this visitor, and how they can pay.
    pub(crate) async fn facts(&self, network: &Network, customer: Option<&Customer>) -> (Facts, Option<PayOptions>) {
        let options = self.pay.options(&Visitor { network, customer }).await;
        let options = options.inspect_err(|error| tracing::error!(%error, "ways to pay could not be read")).ok();
        let open = Doors {
            sign_up: self.door.takes_new_accounts().await,
            pay: options.as_ref().is_some_and(PayOptions::is_open),
        };
        let release = self.downloads.release();
        let has = |program: &str| release.as_deref().is_some_and(|r| r.of(program).next().is_some());
        let telegram = crate::apps::bot(self).await.is_some();
        let released = Released { cli: has("cli"), desktop: has("desktop"), telegram };
        (self.facts_in(network.country, open, released), options)
    }

    fn facts_in(&self, country: Option<Country>, open: Doors, released: Released) -> Facts {
        let now = self.store.now();
        let settings = self.store.settings();
        let mut facts = Facts::new(From {
            settings: &settings,
            site: self.config.site.to_string(),
            api: self.config.api.to_string(),
            listed: listed(&self.store.catalogue(), country, now),
            open,
            released,
            bot_chat: self.config.bot_chat,
            now,
        });
        if !self.config.shows_drafts {
            let mut withheld = crate::docs::withheld(&facts);
            // While nobody is named in them these texts bind nobody (80-server.md 1).
            withheld.extend(crate::legal::withheld(&facts, settings.operator.is_complete()));
            facts.withheld = withheld;
        }
        facts
    }

    /// The documentation for these facts, made when nobody needed it before.
    pub(crate) async fn book(&self, facts: &Arc<Facts>) -> Result<Arc<Book>, SiteError> {
        let changes = changes(&self.store.catalogue(), facts, self.store.now());
        let kept = || {
            let books = lock(&self.books);
            books.iter().find(|k| k.changes == changes && k.facts == *facts).map(|k| Arc::clone(&k.book))
        };
        if let Some(book) = kept() {
            return Ok(book);
        }
        let _turn = self.making.lock().await;
        if let Some(book) = kept() {
            return Ok(book);
        }
        let (own, list) = (Arc::clone(facts), changes.clone());
        let made = tokio::task::spawn_blocking(move || Book::new(&own, list)).await;
        let book = Arc::new(made.map_err(|_| SiteError::Task)??);
        let mut books = lock(&self.books);
        books.push_front(Kept { facts: Arc::clone(facts), changes, book: Arc::clone(&book) });
        books.truncate(MOST_BOOKS);
        Ok(book)
    }

    /// The template engine. The name of the brand is a setting, so it is made again when that changes.
    pub(crate) fn engine(&self) -> Result<Arc<Engine>, SiteError> {
        let settings = self.store.settings();
        let brand = &settings.brand;
        let some = |text: &str| (!text.is_empty()).then(|| text.to_owned());
        let site = blance_ui::Site {
            name: brand.name.clone(),
            url: self.config.site.to_string(),
            api: self.config.api.to_string(),
            support_email: brand.support_email.clone(),
            sales_url: some(&brand.sales_url),
            status_url: some(&brand.status_url),
        };
        let mut engine = lock(&self.engine);
        if let Some((of, engine)) = &*engine
            && is_same(of, &site)
        {
            return Ok(Arc::clone(engine));
        }
        let made = Arc::new(Engine::new(&[&TEMPLATES], Arc::clone(&self.assets), &site, Source::default())?);
        *engine = Some((site, Arc::clone(&made)));
        Ok(made)
    }

    /// Who looks at a page.
    pub(crate) async fn look(&self, asked: &Asked) -> Look {
        let Seen { visit, set_cookies } = if visitor::has_session_cookie(&asked.headers) {
            self.door.visit(&asked.headers, &asked.network).await
        } else {
            Seen::default()
        };
        let settings = self.store.settings();
        let theme = visitor::theme(&asked.headers).or(match settings.brand.theme.as_str() {
            "light" => Some(blance_ui::ThemeChoice::Light),
            "dark" => Some(blance_ui::ThemeChoice::Dark),
            _ => None,
        });
        let person = visit.as_ref().map(|visit| Person { name: visit.customer.username.clone() });
        let mut page = self.blank(theme);
        page.person = person;
        let (facts, options) = self.facts(&asked.network, visit.as_ref().map(|visit| &visit.customer)).await;
        Look { page, visit, set_cookies, facts: Arc::new(facts), options }
    }

    /// What the frame of a page needs when nobody is known.
    pub(crate) fn blank(&self, theme: Option<blance_ui::ThemeChoice>) -> Page {
        Page {
            title: String::new(),
            section: blance_ui::Section::None,
            theme,
            csrf: String::new(),
            once: random_base62(22),
            now: self.store.now(),
            zone: "Asia/Jakarta".to_owned(),
            person: None,
            money: None,
            keys_stopped: 0,
            buy: blance_ui::Buy::Online,
            banner: None,
            flash: None,
            live: None,
            shortcuts: true,
            ops_counts: Default::default(),
        }
    }

    /// Renders a template and sends it with the headers of a public page.
    pub(crate) fn show(&self, look: Look, title: &str, template: &str, data: impl Serialize) -> Response {
        self.show_as(StatusCode::OK, look, title, template, data)
    }

    pub(crate) fn show_as(
        &self,
        status: StatusCode,
        look: Look,
        title: &str,
        template: &str,
        data: impl Serialize,
    ) -> Response {
        let Look { mut page, set_cookies, facts, .. } = look;
        title.clone_into(&mut page.title);
        let data = Framed { frame: Frame::new(&facts, template), data };
        let made = self.engine().and_then(|engine| Ok(engine.page(template, &page, data)?));
        let mut response = match made {
            Ok(html) => html_response(status, html),
            Err(error) => return self.broken(&error, Around { theme: page.theme, ..Around::default() }),
        };
        for cookie in set_cookies {
            response.headers_mut().append(header::SET_COOKIE, cookie);
        }
        response
    }

    /// A page of ours could not be made: that is for the log, the visitor gets the error page.
    pub(crate) fn broken(&self, error: &SiteError, around: Around<'_>) -> Response {
        tracing::error!(%error, "a public page could not be made");
        self.trouble(Trouble::Broken, around)
    }
}

/// Everything about a visitor that a page needs.
pub(crate) struct Look {
    pub page: Page,
    pub visit: Option<blance_accounts::Visit>,
    pub set_cookies: Vec<HeaderValue>,
    pub facts: Arc<Facts>,
    /// How this visitor can pay. `None`: it could not be read.
    pub options: Option<PayOptions>,
}

/// What header and foot of a public page need, beside the page's own data.
#[derive(Serialize)]
struct Framed<D> {
    frame: Frame,
    #[serde(flatten)]
    data: D,
}

#[derive(Serialize)]
struct Frame {
    /// The place that is marked in the header: `docs`, `apps`, or nothing.
    here: &'static str,
    /// Whether people can make an account by themselves.
    is_open: bool,
    /// Whether there is any program to get.
    has_apps: bool,
    withheld: std::collections::BTreeSet<&'static str>,
    company: String,
}

impl Frame {
    fn new(facts: &Facts, template: &str) -> Self {
        Self {
            here: match template {
                "site/apps.html" => "apps",
                docs if docs.starts_with("site/docs/") => "docs",
                _ => "",
            },
            is_open: facts.open.sign_up,
            has_apps: facts.released.any(),
            withheld: facts.withheld.clone(),
            company: facts.operator.company.clone(),
        }
    }
}

/// What came with a request.
pub(crate) struct Asked {
    pub headers: HeaderMap,
    pub network: Network,
    /// The words behind the question mark. The last one counts when a name stands there twice.
    pub query: HashMap<String, String>,
    /// Path and query as they were asked for.
    pub address: String,
}

impl Asked {
    /// For the page about trouble.
    pub fn around(&self) -> Around<'_> {
        Around {
            theme: visitor::theme(&self.headers),
            signed_in: visitor::has_session_cookie(&self.headers),
            request_id: None,
            again: Some(&self.address),
        }
    }

    pub fn word(&self, name: &str) -> &str {
        self.query.get(name).map_or("", String::as_str)
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Asked {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        // The server puts the network there after it has checked the proxy. Without it the country is unknown.
        let network = parts.extensions.get::<Network>().cloned().unwrap_or_else(Network::local);
        let query = url::form_urlencoded::parse(parts.uri.query().unwrap_or_default().as_bytes());
        // More names than these no page knows.
        let query = query.take(20).map(|(name, value)| (name.into_owned(), value.into_owned())).collect();
        let address = parts.uri.path_and_query().map(ToString::to_string).unwrap_or_default();
        Ok(Self { headers: parts.headers.clone(), network, query, address })
    }
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn is_same(a: &blance_ui::Site, b: &blance_ui::Site) -> bool {
    a.name == b.name && a.support_email == b.support_email && a.sales_url == b.sales_url && a.status_url == b.status_url
}

/// A page of the website. It is not kept by anybody in between, because prices, language and theme are those of the visitor.
pub(crate) fn html_response(status: StatusCode, html: String) -> Response {
    let mut response = Response::new(Body::from(html));
    *response.status_mut() = status;
    let out = response.headers_mut();
    for (name, value) in headers::for_page(headers::Kind::Page, false) {
        out.insert(name, HeaderValue::from_static(value));
    }
    out.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    out.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));
    out.insert(header::VARY, HeaderValue::from_static("cookie"));
    response
}
