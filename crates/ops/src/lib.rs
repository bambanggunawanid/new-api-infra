//! The operators' console, reachable only over the private network (50-web.md 4).
//!
//! ```text
//! door      one gate for every request: who knocks, for which host, with which session; the token of every form;
//!           headers, cookies and error pages of every answer
//! desk      one page view of a signed-in operator: asks the database, draws pages, leaves a message for the next page
//! act       every change: a form, a review with before and after, a note, a fresh code; then the change
//! sign_in, me, operators     people who run the service
//! today, money, customers, service, log, find     the pages
//! ```
//!
//! The server calls [`routes`] and serves the router on the operators' listener with
//! `ConnectInfo<SocketAddr>` in the extensions of every request, as `blance_relay::listen::Listening` puts it there. Nothing
//! else may be merged into this router except addresses of the server itself, such as `/metrics`.

use std::sync::{Arc, Mutex, PoisonError};

use axum::Router;
use axum::middleware::from_fn_with_state;
use blance_accounts::Accounts;
use blance_pay::Pay;
use blance_relay::Relay;
use blance_store::Store;
use blance_store::settings::Brand;
use blance_ui::{Assets, Engine, RenderError, Site, Source, TemplateSet};

mod act;
mod config;
mod customers;
mod desk;
mod door;
mod fault;
mod fields;
mod find;
mod flash;
mod log;
mod me;
mod money;
mod operators;
mod service;
mod sign_in;
mod today;
mod words;

pub use config::Config;

/// Every template of this crate. A file that is missing here fails the test in `tests/pages.rs`.
pub static TEMPLATES: TemplateSet = blance_ui::templates!("ops":
    "act.html",
    "customers/list.html",
    "customers/customer.html",
    "find.html",
    "log/audit.html",
    "log/credit.html",
    "log/privacy.html",
    "log/request.html",
    "log/requests.html",
    "log/tabs.html",
    "me.html",
    "message.html",
    "money/codes.html",
    "money/codes_made.html",
    "money/list.html",
    "money/margin.html",
    "money/order.html",
    "money/tabs.html",
    "money/unknown.html",
    "operators.html",
    "secret.html",
    "service/health.html",
    "service/model.html",
    "service/models.html",
    "service/presets.html",
    "service/provider.html",
    "service/providers.html",
    "service/settings.html",
    "service/switches.html",
    "service/tabs.html",
    "sign_in.html",
    "set_up.html",
    "today.html",
);

/// What the console needs.
pub struct Deps {
    pub accounts: Arc<Accounts>,
    pub relay: Arc<Relay>,
    pub pay: Arc<Pay>,
    pub assets: Arc<Assets>,
    pub config: Config,
    /// Where templates are read from: [`Source::default`] is right for every program.
    pub source: Source,
}

/// The console. One in a process.
pub(crate) struct Ops {
    accounts: Arc<Accounts>,
    relay: Arc<Relay>,
    pay: Arc<Pay>,
    assets: Arc<Assets>,
    config: Config,
    source: Source,
    /// Pages carry the name of the brand, which is a setting: a new name makes a new engine.
    engine: Mutex<(Brand, Arc<Engine>)>,
    counted: today::Counted,
}

impl Ops {
    fn new(deps: Deps) -> Result<Arc<Self>, RenderError> {
        let Deps { accounts, relay, pay, assets, config, source } = deps;
        let brand = accounts.store().settings().brand.clone();
        let engine = Mutex::new((brand.clone(), engine(&brand, &config, &assets, source)?));
        let counted = today::Counted::default();
        Ok(Arc::new(Self { accounts, relay, pay, assets, config, source, engine, counted }))
    }

    fn store(&self) -> &Store {
        self.accounts.store()
    }

    fn engine(&self) -> Result<Arc<Engine>, RenderError> {
        let brand = &self.store().settings().brand;
        let mut kept = self.engine.lock().unwrap_or_else(PoisonError::into_inner);
        if kept.0 != *brand {
            *kept = (brand.clone(), engine(brand, &self.config, &self.assets, self.source)?);
        }
        Ok(Arc::clone(&kept.1))
    }
}

fn engine(brand: &Brand, config: &Config, assets: &Arc<Assets>, source: Source) -> Result<Arc<Engine>, RenderError> {
    let link = |text: &str| Some(text.to_owned()).filter(|text| !text.is_empty());
    let site = Site {
        name: brand.name.clone(),
        url: config.site.to_string(),
        api: config.api.to_string(),
        support_email: brand.support_email.clone(),
        sales_url: link(&brand.sales_url),
        status_url: link(&brand.status_url),
    };
    Ok(Arc::new(Engine::new(&[&TEMPLATES], Arc::clone(assets), &site, source)?))
}

/// All addresses of the operators' door. An error means that a template of this crate is broken.
pub fn routes(deps: Deps) -> Result<Router, RenderError> {
    let ops = Ops::new(deps)?;
    let pages = Router::new()
        .merge(sign_in::routes())
        .merge(me::routes())
        .merge(today::routes())
        .merge(money::routes())
        .merge(customers::routes())
        .merge(service::routes())
        .merge(log::routes())
        .merge(operators::routes())
        .merge(find::routes())
        .merge(door::files());
    Ok(pages
        .fallback(async || fault::Fault::NotFound)
        .layer(from_fn_with_state(Arc::clone(&ops), door::door))
        .with_state(ops))
}
