//! The first page. Its words lie in `content/landing.toml`; which of them a visitor reads depends on four things: a
//! session, whether accounts can be made, whether a model is sold, and how this visitor can pay.

mod content;
mod view;

use std::sync::Arc;

use axum::extract::State;
use axum::response::Response;
use blance_store::names::PayMethod;

use crate::site::{Asked, Site};
use content::{Content, Standing};
use view::View;

/// `/`
pub(crate) async fn page(State(site): State<Arc<Site>>, asked: Asked) -> Response {
    let look = site.look(&asked).await;
    let facts = Arc::clone(&look.facts);
    let offers = |method| look.options.as_ref().is_some_and(|o| o.method(method).is_some());
    let settings = site.store.settings();
    let standing = Standing {
        signed_in: look.visit.is_some(),
        closed: !facts.open.sign_up,
        bank: offers(PayMethod::Bank),
        crypto: offers(PayMethod::Crypto),
        has_models: !facts.listed.is_empty(),
        released: facts.released,
        contact: if settings.brand.sales_url.is_empty() {
            format!("mailto:{}", settings.brand.support_email)
        } else {
            settings.brand.sales_url.clone()
        },
    };
    let made = Content::new(&facts, &standing).and_then(|content| {
        let packs = look.options.as_ref().map(|o| o.packs.clone()).unwrap_or_default();
        View::new(content, &facts, &standing, packs, &asked)
    });
    match made {
        Ok(view) => site.show(look, "Home", "site/landing/page.html", view),
        Err(error) => site.broken(&error.into(), asked.around()),
    }
}
