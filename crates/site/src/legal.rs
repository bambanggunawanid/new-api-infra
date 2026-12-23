//! Terms of service and privacy policy.

use std::sync::Arc;

use axum::extract::State;
use axum::response::Response;
use blance_markdown::{runs_text, to_html};
use serde::Serialize;

use crate::Trouble;
use crate::facts::Facts;
use crate::site::{Asked, Site};
use crate::texts::{self, TextError, engine, fill, is_draft};

const TERMS: (&str, &str) = ("terms", include_str!("../content/terms.md"));
const PRIVACY: (&str, &str) = ("privacy", include_str!("../content/privacy.md"));

/// `/terms`
pub(crate) async fn terms(State(site): State<Arc<Site>>, asked: Asked) -> Response {
    show(&site, TERMS, &asked).await
}

/// `/privacy`
pub(crate) async fn privacy(State(site): State<Arc<Site>>, asked: Asked) -> Response {
    show(&site, PRIVACY, &asked).await
}

#[derive(Serialize)]
struct Shown {
    title: String,
    summary: String,
    updated: String,
    updated_words: String,
    html: String,
    contents: Vec<(String, String)>,
    canonical: String,
}

async fn show(site: &Arc<Site>, which: (&'static str, &'static str), asked: &Asked) -> Response {
    let look = site.look(asked).await;
    if look.facts.withheld.iter().any(|path| path.trim_start_matches('/') == which.0) {
        return site.trouble(Trouble::NotYet, asked.around());
    }
    let (shown, _) = match read(which, &look.facts) {
        Ok(made) => made,
        Err(error) => return site.broken(&error.into(), asked.around()),
    };
    let title = shown.title.clone();
    site.show(look, &title, "site/legal.html", shown)
}

fn read((name, file): (&'static str, &'static str), facts: &Facts) -> Result<(Shown, String), TextError> {
    let (head, body) = texts::open(name, file)?;
    let text = texts::unlink(&fill(&engine(), name, body, facts)?, &facts.withheld);
    let document = texts::read(&text);
    let headings = document.headings().into_iter().filter(|h| h.level == 2);
    let shown = Shown {
        updated: head.updated(),
        updated_words: head.updated_words(),
        title: head.title,
        summary: head.summary,
        contents: headings.map(|h| (h.anchor.clone(), runs_text(&h.text))).collect(),
        html: texts::name_tables(&to_html(&document), &mut texts::TableNames::default()),
        canonical: format!("{}/{name}", facts.site),
    };
    Ok((shown, text))
}

/// Titles of the legal texts in which the owner still has to decide something.
pub(crate) fn drafts(facts: &Facts) -> Vec<String> {
    let read = [TERMS, PRIVACY].into_iter().filter_map(|which| read(which, facts).ok());
    read.filter(|(_, text)| is_draft(text)).map(|(shown, _)| shown.title).collect()
}

/// The addresses of the legal texts that cannot be shown on a real address.
pub(crate) fn withheld(facts: &Facts, is_complete: bool) -> Vec<&'static str> {
    let is_open = |which: (&'static str, &'static str)| {
        let text = fill(&engine(), which.0, which.1, facts);
        is_complete && !(is_draft(which.1) && text.is_ok_and(|text| is_draft(&text)))
    };
    [("/terms", TERMS), ("/privacy", PRIVACY)].into_iter().filter(|(_, which)| !is_open(*which)).map(|w| w.0).collect()
}

/// Whether both texts can be shown.
pub(crate) fn are_published(facts: &Facts) -> bool {
    !facts.withheld.contains("/terms") && !facts.withheld.contains("/privacy")
}

/// The day of the last change of a text.
pub(crate) fn updated(name: &str) -> String {
    let which = if name == "terms" { TERMS } else { PRIVACY };
    texts::open(which.0, which.1).map(|(head, _)| head.updated()).unwrap_or_default()
}
