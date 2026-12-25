//! Files for programs: search engines, assistants, our own clients, browsers and shells.

use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;
use blance_common::{Ms, OrderId, wib};
use blance_shapes::{ClientVersions, OAuthPaths, SiteInfo, Versions};
use blance_tiles::{Theme, mark, png};
use blance_ui::Assets;
use tokio::sync::OnceCell;

use crate::Trouble;
use crate::docs::Book;
use crate::downloads::Script;
use crate::facts::Facts;
use crate::legal;
use crate::site::{Asked, Site, SiteError};

/// Clients older than this cannot speak with this server and say so.
const OLDEST_CLIENT: &str = "0.1.0";
/// `security.txt` is read as true for that long.
const SECURITY_DAYS: u64 = 180;

/// A text for programs. Everybody may keep it for a few minutes.
pub(crate) fn file(kind: &'static str, body: impl Into<Body>) -> Response {
    kept(kind, "public, max-age=300", body)
}

/// A text that depends on who asks, for example on the country: nobody in between keeps it for others.
pub(crate) fn own_file(kind: &'static str, body: impl Into<Body>) -> Response {
    kept(kind, "private, no-cache", body)
}

fn kept(kind: &'static str, how: &'static str, body: impl Into<Body>) -> Response {
    let headers =
        [(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, how), (header::X_CONTENT_TYPE_OPTIONS, "nosniff")];
    (headers, body.into()).into_response()
}

const TEXT: &str = "text/plain; charset=utf-8";

/// `/robots.txt` of the website.
pub(crate) async fn robots(State(site): State<Arc<Site>>) -> Response {
    let mut out = "User-agent: *\nAllow: /\n".to_owned();
    for path in [
        "/app",
        "/api/",
        "/oauth/",
        "/login",
        "/signup",
        "/forgot",
        "/reset",
        "/authorize",
        "/device",
        "/pay/",
        "/confirm",
        "/docs/search",
    ] {
        let _ = writeln!(out, "Disallow: {path}");
    }
    // "/app" would also hide the page about the programs.
    out.push_str("Allow: /apps\n");
    let _ = write!(out, "\nSitemap: {}\n", site.config.site.at("/sitemap.xml"));
    file(TEXT, out)
}

/// For the host of the API, where nothing is for a search engine.
pub fn api_routes() -> Router {
    Router::new().route("/robots.txt", get(|| async { file(TEXT, "User-agent: *\nDisallow: /\n") }))
}

/// `/assets/…`: styles, fonts and scripts of every page. An address with an old hash gets the present file, which nobody
/// may keep, because two releases run at once during a deploy (80-server.md 4).
pub fn asset_routes(assets: Arc<Assets>) -> Router {
    let answer = |State(assets): State<Arc<Assets>>, request: Request| async move {
        let Some((asset, is_ours)) = assets.find(request.uri().path()) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        let how = if is_ours { "public, max-age=31536000, immutable" } else { "no-store" };
        kept(asset.content_type, how, Bytes::from(asset.body.to_vec()))
    };
    Router::new().route("/assets/{file}", get(answer)).with_state(assets)
}

async fn book(site: &Arc<Site>, asked: &Asked) -> Result<(Arc<Facts>, Arc<Book>), SiteError> {
    let facts = Arc::new(site.facts(&asked.network, None).await.0);
    let book = site.book(&facts).await?;
    Ok((facts, book))
}

/// `/sitemap.xml`: every page that is published.
pub(crate) async fn sitemap(State(site): State<Arc<Site>>, asked: Asked) -> Response {
    let (facts, book) = match book(&site, &asked).await {
        Ok(found) => found,
        Err(error) => return site.broken(&error, asked.around()),
    };
    let mut out =
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n"
            .to_owned();
    let mut add = |path: &str, day: &str| {
        let day = if day.is_empty() { String::new() } else { format!("<lastmod>{day}</lastmod>") };
        let _ = writeln!(out, "<url><loc>{}{path}</loc>{day}</url>", facts.site);
    };
    add("/", "");
    add("/apps", "");
    if legal::are_published(&facts) {
        add("/terms", &legal::updated("terms"));
        add("/privacy", &legal::updated("privacy"));
    }
    for page in book.list() {
        add(page.path, page.updated);
    }
    out.push_str("</urlset>\n");
    file("application/xml; charset=utf-8", out)
}

/// `/llms.txt` and `/docs/llms.txt`: what the pages say, for assistants.
pub(crate) async fn llms(State(site): State<Arc<Site>>, asked: Asked) -> Response {
    let (facts, book) = match book(&site, &asked).await {
        Ok(found) => found,
        Err(error) => return site.broken(&error, asked.around()),
    };
    let mut out = format!(
        "# {}\n\n> One prepaid API for AI models, in rupiah. It takes requests in OpenAI's format and in Anthropic's format. \
         Every API key has a hard cap.\n\nBase URL for OpenAI SDKs: {}/v1\nBase URL for Anthropic SDKs: {}\n\n## Documentation\n\n",
        facts.brand, facts.api, facts.api
    );
    for page in book.list() {
        let _ = writeln!(out, "- [{}]({}/docs/{}.md): {}", page.title, facts.site, page.name, page.summary);
    }
    if legal::are_published(&facts) {
        let _ = write!(out, "\n## Legal\n\n- [Terms]({0}/terms)\n- [Privacy]({0}/privacy)\n", facts.site);
    }
    file(TEXT, out)
}

/// `/.well-known/blance.json`: how our clients find everything.
pub(crate) async fn site_info(State(site): State<Arc<Site>>, asked: Asked) -> Response {
    let release = site.downloads.release();
    let versions = |program: &str| {
        let release = release.as_deref().filter(|r| r.of(program).next().is_some())?;
        Some(Versions { latest: release.version.clone(), minimum: OLDEST_CLIENT.to_owned() })
    };
    let info = SiteInfo {
        api_base: site.config.api.to_string(),
        site: site.config.site.to_string(),
        name: site.store.settings().brand.name.clone(),
        oauth: OAuthPaths::default(),
        clients: ClientVersions { cli: versions("cli"), desktop: versions("desktop") },
        telegram_bot: crate::apps::bot(&site).await,
        downloads: site.downloads.folder().map(ToString::to_string),
    };
    match serde_json::to_vec(&info) {
        // A client that begins with an old address would send its token there (60-clients.md 7.1).
        Ok(json) => kept("application/json", "no-store", json),
        Err(_) => site.trouble(Trouble::Broken, asked.around()),
    }
}

/// `/.well-known/security.txt` (RFC 9116). Without an address for reports there is no such file.
pub(crate) async fn security(State(site): State<Arc<Site>>) -> Response {
    let to = site.store.settings().brand.support_email.clone();
    if to.is_empty() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let until: Ms = wib::day_start(site.store.now()).plus(Duration::from_secs(SECURITY_DAYS * 86_400));
    let canonical = site.config.site.at("/.well-known/security.txt");
    let text = format!(
        "Contact: mailto:{to}\nExpires: {}\nPreferred-Languages: en, id\nCanonical: {canonical}\n",
        until.rfc3339()
    );
    file(TEXT, text)
}

/// `/favicon.svg`
pub(crate) async fn favicon() -> Response {
    kept("image/svg+xml", "public, max-age=86400", mark::favicon())
}

/// `/apple-touch-icon.png`
pub(crate) async fn touch_icon(State(site): State<Arc<Site>>) -> Response {
    picture(&site.touch_icon, || png::render(&mark::touch_icon(), 1.0)).await
}

/// `/og.png`: the picture that a chat shows beside a link to us.
pub(crate) async fn preview(State(site): State<Arc<Site>>) -> Response {
    picture(&site.preview, || png::link_preview(&["No key can spend", "past its cap."], Theme::Light)).await
}

/// Draws a picture once, away from the threads that answer.
async fn picture<F>(once: &OnceCell<Bytes>, draw: F) -> Response
where
    F: FnOnce() -> Result<Vec<u8>, png::PictureError> + Send + 'static,
{
    let drawn = || async {
        let drawn = tokio::task::spawn_blocking(draw).await.map_err(|_| ())?;
        drawn.map(Bytes::from).map_err(|error| tracing::error!(%error, "a picture could not be drawn"))
    };
    match once.get_or_try_init(drawn).await {
        Ok(bytes) => kept("image/png", "public, max-age=86400", bytes.clone()),
        Err(()) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// `/install.sh`
pub(crate) async fn install_sh(State(site): State<Arc<Site>>) -> Response {
    install(&site, Script::Shell)
}

/// `/install.ps1`
pub(crate) async fn install_ps1(State(site): State<Arc<Site>>) -> Response {
    install(&site, Script::PowerShell)
}

/// Always a script, also when there is nothing to install: it is read by a shell, not by a person.
fn install(site: &Site, script: Script) -> Response {
    let release = site.downloads.release().filter(|r| r.of("cli").next().is_some());
    let text = match release {
        Some(release) => script.filled(&release, &site.config.site.to_string()),
        None => script.nothing().to_owned(),
    };
    kept(TEXT, "no-cache", text)
}

/// `/pay/return?o=`: where a payment provider sends the browser back to. It decides nothing (PAR-229).
pub(crate) async fn pay_return(asked: Asked) -> Redirect {
    match asked.word("o").parse::<OrderId>() {
        Ok(order) => Redirect::to(&format!("/app/money/{order}")),
        Err(_) => Redirect::to("/app/money"),
    }
}
