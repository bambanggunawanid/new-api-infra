//! Landing page, terms, docs, downloads, files for machines, error pages.
//!
//! ```text
//! Site::new(Deps { … }) ──► routes(site)            the pages of the website
//!                       ├─► api_routes()            /robots.txt on the host of the API
//!                       ├─► asset_routes(assets)    /assets/…, for every page of every crate
//!                       ├─► with_error_pages(…)     around the finished router of a door
//!                       └─► site.jobs()             the list of downloads
//! ```
//!
//! The texts lie in `content/`; `content/names.toml` explains the names in them. Nothing here changes anything: no page has
//! a form that is posted, so no page needs a token.

mod apps;
mod config;
mod docs;
mod downloads;
mod errors;
mod facts;
mod landing;
mod legal;
mod machine;
mod offer;
mod site;
mod texts;
mod visitor;

use std::sync::Arc;

use axum::Router;
use axum::response::Redirect;
use axum::routing::get;
use blance_ui::{StaticFile, TemplateSet};

pub use config::Config;
pub use downloads::{Release, ReleaseError, ReleaseFile};
pub use errors::{Around, Trouble, with_error_pages};
pub use machine::{api_routes, asset_routes};
pub use site::{Deps, Site};
pub use visitor::{Door, Seen};

/// Every template of this crate.
pub static TEMPLATES: TemplateSet = blance_ui::templates!("site":
    "apps.html",
    "docs/estimator.html",
    "docs/frame.html",
    "docs/page.html",
    "docs/search.html",
    "docs/tables.html",
    "error.html",
    "layout.html",
    "landing/page.html",
    "landing/picture.html",
    "landing/prices.html",
    "legal.html",
);

/// The files of this crate for [`blance_ui::Assets::new`].
pub const STATIC: &[StaticFile] =
    &[StaticFile { name: "docs.js", bytes: include_bytes!("../static/docs.js").as_slice() }];

/// Every address of the website that belongs to nobody's account.
pub fn routes(site: Arc<Site>) -> Router {
    Router::new()
        .route("/", get(landing::page))
        .route("/apps", get(apps::page))
        .route("/terms", get(legal::terms))
        .route("/privacy", get(legal::privacy))
        .route("/docs/", get(docs::index))
        .route("/docs/search", get(docs::search))
        .route("/docs/{name}", get(docs::page))
        .route("/pay/return", get(machine::pay_return))
        .route("/pay/return/", get(machine::pay_return))
        .route("/robots.txt", get(machine::robots))
        .route("/sitemap.xml", get(machine::sitemap))
        .route("/llms.txt", get(machine::llms))
        .route("/.well-known/blance.json", get(machine::site_info))
        .route("/.well-known/security.txt", get(machine::security))
        .route("/favicon.svg", get(machine::favicon))
        .route("/apple-touch-icon.png", get(machine::touch_icon))
        .route("/og.png", get(machine::preview))
        .route("/install.sh", get(machine::install_sh))
        .route("/install.ps1", get(machine::install_ps1))
        .merge(moved())
        .with_state(site)
}

/// Addresses of the first website, and the usual ways to miss one.
fn moved() -> Router<Arc<Site>> {
    let to = |target: &'static str| get(move || async move { Redirect::permanent(target) });
    Router::new()
        .route("/index.html", to("/"))
        .route("/terms.html", to("/terms"))
        .route("/privacy.html", to("/privacy"))
        .route("/apps/", to("/apps"))
        .route("/docs", to("/docs/"))
        .route("/docs/{name}/", get(docs::old_address))
        .route("/docs/{name}/index.html", get(docs::old_address))
}
