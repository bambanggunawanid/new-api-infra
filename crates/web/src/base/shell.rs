//! From a template and its data to an answer, with the frame around it.

use std::collections::BTreeMap;
use std::fmt::Display;
use std::sync::Arc;

use axum::http::{HeaderName, HeaderValue, StatusCode};
use axum::response::IntoResponse as _;
use blance_accounts::{Theme, Visit};
use blance_common::{Ms, random_base62};
use blance_pay::Visitor;
use blance_store::StoreError;
use blance_ui::{Banner, Buy, Engine, Money, Page, Person, RenderError, Section, SpentBy, ThemeChoice, headers};
use serde::Serialize;

use super::answer::Answer;
use super::front::Front;
use super::who::SignedIn;

/// One field of a form for the macros of `ui/parts/form.html`: what was typed, and what is wrong with it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct F<T = String> {
    pub value: T,
    pub error: Option<String>,
}

impl<T> F<T> {
    pub fn new(value: impl Into<T>) -> Self {
        Self { value: value.into(), error: None }
    }

    pub fn wrong(value: impl Into<T>, error: impl Into<String>) -> Self {
        Self { value: value.into(), error: Some(error.into()) }
    }
}

/// Regions of a page that could not be read. The template sees `broken.<name>`, the id of the request, and shows
/// `part.broken("The requests", broken.<name>, again)` in their place; the rest of the page stays.
#[derive(Debug, Serialize)]
#[serde(transparent)]
pub struct Broken {
    regions: BTreeMap<&'static str, String>,
    #[serde(skip)]
    request_id: String,
}

impl Broken {
    pub fn new(front: &Front) -> Self {
        Self { regions: BTreeMap::new(), request_id: front.request_id().to_owned() }
    }

    /// The value, or `None` and a note that this region is broken.
    pub fn or<T, E: Display>(&mut self, name: &'static str, read: Result<T, E>) -> Option<T> {
        read.inspect_err(|error| {
            tracing::error!(%error, region = name, request_id = self.request_id, "a region of a page could not be read");
            self.regions.insert(name, self.request_id.clone());
        })
        .ok()
    }
}

/// A page that is about to be shown.
#[must_use]
pub struct Shell {
    front: Front,
    visit: Option<Visit>,
    csrf: String,
    title: String,
    section: Section,
    live: Option<String>,
    kind: headers::Kind,
    is_step: bool,
    status: StatusCode,
}

impl Shell {
    pub(super) fn of_customer(who: SignedIn, title: &str) -> Self {
        let csrf = super::who::Who::token(&who);
        Self::new((*who).clone(), csrf, Some(who.visit), title)
    }

    pub(super) fn of_visitor(front: Front, csrf: String, title: &str) -> Self {
        // Its forms are worth something only together with this cookie.
        front.set_cookies(&[front.stranger.set_cookie()]);
        Self::new(front, csrf, None, title)
    }

    fn new(front: Front, csrf: String, visit: Option<Visit>, title: &str) -> Self {
        Self {
            front,
            visit,
            csrf,
            title: title.to_owned(),
            section: Section::None,
            live: None,
            kind: headers::Kind::Page,
            is_step: false,
            status: StatusCode::OK,
        }
    }

    /// Another title, for a page whose name is known only after reading.
    pub fn title(self, title: &str) -> Self {
        Self { title: title.to_owned(), ..self }
    }

    /// The entry of the navigation that is marked.
    pub fn section(self, section: Section) -> Self {
        Self { section, ..self }
    }

    /// Where the live updates of this page come from.
    pub fn live(self, address: impl Into<String>) -> Self {
        Self { live: Some(address.into()), ..self }
    }

    /// For the bot check and for the page that ends at a program.
    pub fn kind(self, kind: headers::Kind) -> Self {
        Self { kind, ..self }
    }

    /// A step before the console, for somebody who is signed in: no navigation. The balance is there for the template.
    pub fn step(self) -> Self {
        Self { is_step: true, ..self }
    }

    /// Another status than 200.
    pub fn status(self, status: StatusCode) -> Self {
        Self { status, ..self }
    }

    /// The page. `data` is a structure whose fields the template sees by name.
    pub async fn show(self, template: &str, data: impl Serialize + Send + Sync) -> Answer {
        let page = self.page().await;
        let made = self.front.web().engine().and_then(|engine| engine.page(template, &page, data));
        let html = match made {
            Ok(html) => html,
            Err(error) => return error.into(),
        };
        let mut response = Answer::html(self.status, html).into_response();
        for (name, value) in headers::for_page(self.kind, true) {
            response.headers_mut().insert(HeaderName::from_static(name), HeaderValue::from_static(value));
        }
        response.into()
    }

    /// The form again, as it was typed, with what is wrong: 422.
    pub async fn wrong(self, template: &str, data: impl Serialize + Send + Sync) -> Answer {
        self.status(StatusCode::UNPROCESSABLE_ENTITY).show(template, data).await
    }

    /// What the page is about. When it cannot be read one sentence stands in its place and the frame stays (PAR-012):
    /// `let (shell, home) = shell.need("Your account", read).await?`. What does not exist is 404.
    pub async fn need<T: Send>(self, what: &'static str, read: Result<T, StoreError>) -> Result<(Self, T), Answer> {
        let error = match read {
            Ok(value) => return Ok((self, value)),
            Err(StoreError::NotFound(_)) => return Err(Answer::not_found()),
            Err(error) => error,
        };
        let request_id = self.front.request_id().to_owned();
        tracing::error!(%error, what, request_id, "a page could not be read");
        let shown = Unread { what, request_id, again: self.front.address().to_owned() };
        let status = match error {
            StoreError::Busy | StoreError::Closed => StatusCode::SERVICE_UNAVAILABLE,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        Err(self.status(status).show("web/base/broken.html", shown).await)
    }

    /// Makes the parts of this page again for its live messages.
    pub fn parts(&self) -> Result<Parts, Answer> {
        Ok(Parts { engine: self.front.web().engine()?, page: self.bare() })
    }

    async fn page(&self) -> Page {
        let mut page = self.bare();
        page.flash = self.front.take_message();
        if let Some(visit) = &self.visit {
            self.frame(visit, &mut page).await;
        }
        page
    }

    /// Everything that needs no question to anybody.
    fn bare(&self) -> Page {
        let web = self.front.web();
        let zone = self.visit.as_ref().map_or("Asia/Jakarta", |visit| visit.customer.zone.name());
        Page {
            title: self.title.clone(),
            section: self.section,
            theme: self.front.cookie("theme").and_then(ThemeChoice::parse).or_else(|| web.usual_theme()),
            csrf: self.csrf.clone(),
            once: random_base62(22),
            now: web.store.now(),
            zone: zone.to_owned(),
            person: None,
            money: None,
            keys_stopped: 0,
            buy: Buy::Online,
            banner: None,
            flash: None,
            // Loading a page again would take away what is wrong with a form.
            live: self.live.clone().filter(|_| self.status.is_success()),
            shortcuts: true,
            ops_counts: Default::default(),
        }
    }

    /// What stands on every page of a customer. When it cannot be read the page is still shown, without it.
    async fn frame(&self, visit: &Visit, page: &mut Page) {
        let (web, customer) = (self.front.web(), &visit.customer);
        page.theme = self.theme_of(customer.theme);
        if self.is_step {
            let who = customer.clone();
            match web.store.read(move |c| blance_views::frame(c, &who)).await {
                Ok(frame) => page.money = Some(money(&frame)),
                Err(error) => tracing::error!(%error, "the balance beside a step could not be read"),
            }
            return;
        }
        let shown = if customer.display_name.is_empty() { &customer.username } else { &customer.display_name };
        page.person = Some(Person { name: shown.clone() });
        let visitor = Visitor { network: self.front.network(), customer: Some(customer) };
        let who = customer.clone();
        let (frame, options) =
            tokio::join!(web.store.read(move |c| blance_views::frame(c, &who)), web.pay.options(&visitor));
        match options {
            Ok(options) if options.is_open() => {}
            Ok(_) => page.buy = Buy::Contact,
            Err(error) => tracing::error!(%error, "the ways to pay could not be read"),
        }
        let frame = match frame {
            Ok(frame) => frame,
            Err(error) => {
                tracing::error!(%error, request_id = self.front.request_id(), "the frame of a page could not be read");
                return;
            }
        };
        page.keys_stopped = u32::try_from(frame.keys_stopped).unwrap_or(u32::MAX);
        page.banner = frame.low.map(banner);
        page.money = Some(money(&frame));
    }

    /// The account decides. The cookie follows it, because pages without a session know only the cookie.
    fn theme_of(&self, theme: Theme) -> Option<ThemeChoice> {
        let (choice, word) = match theme {
            Theme::System => (None, ""),
            Theme::Light => (Some(ThemeChoice::Light), "light"),
            Theme::Dark => (Some(ThemeChoice::Dark), "dark"),
        };
        if self.front.cookie("theme").unwrap_or_default() != word {
            let age = if word.is_empty() { 0 } else { 31_536_000 };
            self.front.set(&format!("theme={word}; Max-Age={age}; Path=/; Secure; HttpOnly; SameSite=Lax"));
        }
        choice
    }
}

/// See [`Shell::need`].
#[derive(Serialize)]
struct Unread {
    what: &'static str,
    request_id: String,
    again: String,
}

/// Parts of an open page, made again while something happens. It asks the database nothing.
#[derive(Clone)]
pub struct Parts {
    engine: Arc<Engine>,
    page: Page,
}

impl Parts {
    /// Elements with ids that replace those on the page.
    pub fn make(&self, now: Ms, template: &str, data: impl Serialize) -> Result<String, RenderError> {
        self.engine.fragment(template, &Page { now, ..self.page.clone() }, data)
    }
}

fn money(frame: &blance_views::Frame) -> Money {
    let spent = |part: &blance_views::StripPart| SpentBy { tile: part.tile, amount_idr_micro: part.amount_idr_micro };
    Money {
        balance_idr_micro: frame.balance.balance_idr_micro,
        held_idr_micro: frame.balance.held_idr_micro,
        spent: frame.strip.iter().map(spent).collect(),
    }
}

fn banner(low: blance_views::Low) -> Banner {
    match low {
        blance_views::Low::Empty => Banner::Empty,
        blance_views::Low::TooLow => Banner::TooLow,
        blance_views::Low::Days { days } => Banner::Low { days: u32::try_from(days).unwrap_or(0) },
    }
}
