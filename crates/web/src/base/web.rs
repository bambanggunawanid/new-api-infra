//! The handle of this crate.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};

use blance_accounts::Accounts;
use blance_common::{Env, Origin, Problem, UserId};
use blance_pay::Pay;
use blance_relay::Relay;
use blance_store::Store;
use blance_ui::{Assets, Engine, RenderError, Site, Source, ThemeChoice};

use super::again::Again;
use super::limits::Limits;
use super::revealed::Revealed;
use crate::TEMPLATES;
use crate::live::Seats;

/// Settings of the customer's pages.
#[derive(Clone, Debug)]
pub struct Config {
    /// `SITE_URL`
    pub site: Origin,
    /// `API_URL`, for the lines that people copy into their programs.
    pub api: Origin,
}

impl Config {
    /// Reads `SITE_URL` and `API_URL`.
    pub fn from_env(env: &Env) -> Result<Self, Vec<Problem>> {
        let mut read = env.reader();
        let (site, api) = (read.need::<Origin>("SITE_URL"), read.need::<Origin>("API_URL"));
        read.build(|| Some(Self { site: site?, api: api? }))
    }
}

/// What this crate needs.
pub struct Deps {
    pub store: Store,
    pub accounts: Arc<Accounts>,
    pub pay: Arc<Pay>,
    /// Answers the Playground.
    pub relay: Arc<Relay>,
    /// Shared with all doors. The server adds [`STATIC`](crate::STATIC) of this crate to its files.
    pub assets: Arc<Assets>,
    pub config: Config,
}

/// The customer's pages. One in a process.
pub struct Web {
    pub store: Store,
    pub accounts: Arc<Accounts>,
    pub pay: Arc<Pay>,
    pub relay: Arc<Relay>,
    pub config: Config,
    assets: Arc<Assets>,
    engine: Mutex<Option<(Site, Arc<Engine>)>>,
    pub(super) limits: Limits,
    pub(super) again: Again,
    pub(crate) revealed: Revealed,
    pub(crate) live: Seats,
    /// Customers of whom we know everything the console asks for. That never changes back.
    complete: Mutex<HashSet<UserId>>,
}

/// More customers than that are asked about again.
const MOST_COMPLETE: usize = 100_000;

impl Web {
    pub fn new(deps: Deps) -> Arc<Self> {
        let Deps { store, accounts, pay, relay, assets, config } = deps;
        Arc::new(Self {
            store,
            accounts,
            pay,
            relay,
            config,
            assets,
            engine: Mutex::default(),
            limits: Limits::default(),
            again: Again::default(),
            revealed: Revealed::default(),
            live: Seats::default(),
            complete: Mutex::default(),
        })
    }

    /// The template engine. The name of the brand is a setting, so it is made again when that changes.
    pub(super) fn engine(&self) -> Result<Arc<Engine>, RenderError> {
        let settings = self.store.settings();
        let brand = &settings.brand;
        let some = |text: &String| (!text.is_empty()).then(|| text.clone());
        let mut engine = self.engine.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((site, engine)) = &*engine
            && site.name == brand.name
            && site.support_email == brand.support_email
            && site.sales_url == some(&brand.sales_url)
            && site.status_url == some(&brand.status_url)
        {
            return Ok(Arc::clone(engine));
        }
        let site = Site {
            name: brand.name.clone(),
            url: self.config.site.to_string(),
            api: self.config.api.to_string(),
            support_email: brand.support_email.clone(),
            sales_url: some(&brand.sales_url),
            status_url: some(&brand.status_url),
        };
        let made = Arc::new(Engine::new(&[&TEMPLATES], Arc::clone(&self.assets), &site, Source::default())?);
        *engine = Some((site, Arc::clone(&made)));
        Ok(made)
    }

    /// The look for visitors who chose none.
    pub(super) fn usual_theme(&self) -> Option<ThemeChoice> {
        ThemeChoice::parse(self.store.settings().brand.theme.as_str())
    }

    pub(super) fn is_known_complete(&self, user: UserId) -> bool {
        self.complete.lock().unwrap_or_else(PoisonError::into_inner).contains(&user)
    }

    pub(super) fn is_complete(&self, user: UserId) {
        let mut known = self.complete.lock().unwrap_or_else(PoisonError::into_inner);
        if known.len() >= MOST_COMPLETE {
            known.clear();
        }
        known.insert(user);
    }
}
