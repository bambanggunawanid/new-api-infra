use std::sync::Arc;

use anyhow::Context as _;
use axum::Router;
use blance_accounts::Accounts;
use blance_api::Api;
use blance_common::{Job, Stop};
use blance_pay::Pay;
use blance_relay::Relay;
use blance_site::Site;
use blance_store::Store;
use blance_ui::{Assets, Source, StaticFile};
use blance_web::Web;

use crate::settings::{Binds, Settings};

/// One handle of every crate, on one database.
pub struct House {
    pub store: Store,
    pub accounts: Arc<Accounts>,
    pub relay: Arc<Relay>,
    pub pay: Arc<Pay>,
    pub site: Arc<Site>,
    pub web: Arc<Web>,
    pub programs: Arc<Api>,
    pub assets: Arc<Assets>,
    /// Work that goes on after an answer, such as asking a payment provider.
    pub stop: Stop,
}

impl House {
    /// Builds everything. Nothing runs yet, and nothing is asked outside.
    pub fn new(settings: &Settings, store: Store) -> anyhow::Result<Self> {
        let stop = Stop::new();
        let accounts = Accounts::new(store.clone(), settings.accounts.clone());
        let relay = Relay::new(settings.relay.clone(), store.clone()).context("The model API cannot start")?;
        let deps = blance_pay::Deps { store: store.clone(), config: settings.pay.clone(), stop: stop.clone() };
        let pay = Pay::new(deps).context("The payments cannot start")?;
        let files: Vec<StaticFile> = [blance_web::STATIC, blance_site::STATIC].concat();
        let assets = Arc::new(Assets::new(&files, Source::Embedded));
        let site = Site::new(blance_site::Deps {
            store: store.clone(),
            pay: pay.clone(),
            door: accounts.clone(),
            assets: assets.clone(),
            config: settings.public.clone(),
        });
        let web = Web::new(blance_web::Deps {
            store: store.clone(),
            accounts: accounts.clone(),
            pay: pay.clone(),
            relay: relay.clone(),
            assets: assets.clone(),
            config: settings.pages.clone(),
        });
        let programs = Api::new(blance_api::Deps {
            store: store.clone(),
            accounts: accounts.clone(),
            relay: relay.clone(),
            config: settings.programs.clone(),
        });
        Ok(Self { store, accounts, relay, pay, site, web, programs, assets, stop })
    }

    /// The website: public pages, sign-in, console, payment callbacks, the account API.
    pub fn website(&self) -> Router {
        let public = blance_site::routes(self.site.clone()).merge(blance_site::asset_routes(self.assets.clone()));
        Router::new()
            .merge(public)
            .merge(blance_web::routes(self.web.clone()))
            .merge(blance_pay::routes(self.pay.clone()))
            .merge(blance_api::public(self.programs.clone()))
    }

    /// The host of the model API.
    pub fn api(&self) -> Router {
        blance_site::api_routes().merge(blance_relay::routes(self.relay.clone()))
    }

    /// The operators' console. An error means that one of its templates is broken.
    pub fn console(&self, settings: &Settings, binds: &Binds) -> anyhow::Result<Router> {
        let config = blance_ops::Config {
            ops: settings.ops.clone(),
            site: settings.site.clone(),
            api: settings.api.clone(),
            proxy: binds.ops_proxy,
            bot_check: settings.accounts.turnstile.is_some(),
            // Those of the payments are added there.
            warnings: settings.remarks.clone(),
        };
        blance_ops::routes(blance_ops::Deps {
            accounts: self.accounts.clone(),
            relay: self.relay.clone(),
            pay: self.pay.clone(),
            assets: self.assets.clone(),
            config,
            source: Source::Embedded,
        })
        .context("The operators' console cannot start")
    }

    /// What the bot asks. It has to show its password for everything.
    pub fn for_the_bot(&self) -> Router {
        blance_api::internal(self.programs.clone())
    }

    /// The regular work of every crate. The server adds its own.
    pub fn jobs(&self) -> Vec<Job> {
        [self.accounts.jobs(), self.relay.jobs(), self.pay.jobs(), self.site.jobs()].concat()
    }
}
