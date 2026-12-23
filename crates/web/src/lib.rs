//! The customer's pages: everything before the sign-in, and the console.
//!
//! [`Web::new`] makes the handle, [`routes`] the router. The server puts a [`blance_common::Network`] into the extensions
//! of every request, mounts `/assets/…` once for all crates, and stands the error pages of the crate `site` around it:
//! handlers here end with a bare status when there is nothing to show.

use std::sync::Arc;

use axum::Router;
use blance_ui::TemplateSet;

pub mod auth;
pub mod base;
mod find;
mod home;
mod keys;
pub mod live;
mod requests;

pub use base::{Config, Deps, Web};

/// The scripts of this crate, for [`blance_ui::Assets::new`].
pub const STATIC: &[blance_ui::StaticFile] = &[];

/// Every address of the customer's website, as one list.
pub fn pages() -> base::Pages {
    base::Pages::new()
        .join(auth::pages())
        .join(home::pages())
        .join(keys::pages())
        .join(requests::pages())
        .join(find::pages())
        .join(live::pages())
}

/// The router of the customer's pages. It has no fallback and no `/assets`.
pub fn routes(web: Arc<Web>) -> Router {
    pages().into_router(web)
}

/// Every template of this crate. A file that is missing here fails the test in `tests/pages.rs`.
pub static TEMPLATES: TemplateSet = blance_ui::templates!("web":
    "auth/about.html",
    "auth/address.html",
    "auth/allow.html",
    "auth/check.html",
    "auth/code.html",
    "auth/confirm.html",
    "auth/forgot.html",
    "auth/frame.html",
    "auth/login.html",
    "auth/questions.html",
    "auth/reset.html",
    "auth/say.html",
    "auth/says.html",
    "auth/side.html",
    "auth/signup.html",
    "base/broken.html",
    "build/connect.html",
    "build/first_call.html",
    "build/prices.html",
    "build/tabs.html",
    "build/try.html",
    "find/page.html",
    "home/floor.html",
    "home/held.html",
    "home/new.html",
    "home/page.html",
    "home/status.html",
    "keys/ask.html",
    "keys/delete.html",
    "keys/edit.html",
    "keys/key.html",
    "keys/limits.html",
    "keys/list.html",
    "keys/new.html",
    "keys/raise.html",
    "live/balance.html",
    "live/refused.html",
    "live/running.html",
    "live/settled.html",
    "money/page.html",
    "money/payment.html",
    "requests/detail.html",
    "requests/list.html",
    "requests/request.html",
);
