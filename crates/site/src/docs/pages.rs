//! The addresses of the documentation.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use blance_money::Micros;
use serde::Serialize;

use super::book::{Book, DocPage, Group};
use super::code::choice;
use super::files::path;
use super::search::Found;
use super::tables::{Change, ErrorRow, endpoint_path, errors};
use crate::Trouble;
use crate::facts::Facts;
use crate::offer::Listed;
use crate::site::{Asked, Look, Site};
use crate::visitor::cookie;

/// The cookie that remembers the language of the samples. It ends after a year, as the privacy policy says.
const LANGUAGE: &str = "docs_lang";

/// `/docs/`
pub(crate) async fn index(State(site): State<Arc<Site>>, asked: Asked) -> Response {
    show(&site, "index", &asked).await
}

/// `/docs/quickstart`, and `/docs/quickstart.md` for programs that read Markdown.
pub(crate) async fn page(State(site): State<Arc<Site>>, Path(name): Path<String>, asked: Asked) -> Response {
    if name == "index" {
        return Redirect::permanent("/docs/").into_response();
    }
    if name == "llms.txt" {
        return crate::machine::llms(State(site), asked).await;
    }
    match name.strip_suffix(".md") {
        Some(name) => markdown(&site, name, &asked).await,
        None => show(&site, &name, &asked).await,
    }
}

/// `/docs/quickstart/` was the address of the first website.
pub(crate) async fn old_address(Path(name): Path<String>) -> Response {
    let plain = name.bytes().all(|b| b.is_ascii_lowercase() || b == b'-');
    Redirect::permanent(&if plain { path(&name) } else { "/docs/".to_owned() }).into_response()
}

async fn markdown(site: &Arc<Site>, name: &str, asked: &Asked) -> Response {
    let facts = Arc::new(site.facts(&asked.network, None).await.0);
    let book = match site.book(&facts).await {
        Ok(book) => book,
        Err(error) => return site.broken(&error, asked.around()),
    };
    let Some(page) = book.page(name) else { return site.trouble(Trouble::NotFound, asked.around()) };
    // Links lead back to the website from wherever the text is read.
    let body = page.markdown.replace("](/", &format!("]({}/", facts.site));
    let text = format!("# {}\n\n{}\n\n{body}", page.title, page.summary);
    crate::machine::own_file("text/markdown; charset=utf-8", text)
}

/// A page of the documentation as its template sees it.
#[derive(Serialize)]
struct Shown<'a> {
    doc: &'a DocPage,
    groups: Vec<Group<'a>>,
    before: Option<&'a DocPage>,
    after: Option<&'a DocPage>,
    canonical: String,
    /// For every code block the number of the open tab.
    open: Vec<usize>,
    q: &'a str,
    #[serde(flatten)]
    tables: Tables<'a>,
}

/// What the tables on a page show. Only the page that needs one gets it.
#[derive(Default, Serialize)]
struct Tables<'a> {
    listed: Vec<Row<'a>>,
    date: &'a str,
    errors: Vec<ErrorRow>,
    in_stream: &'static str,
    changes: &'a [Change],
    estimate: Option<Estimate>,
}

#[derive(Serialize)]
struct Row<'a> {
    #[serde(flatten)]
    card: &'a blance_shapes::ModelCard,
    paths: Vec<&'static str>,
}

fn rows(listed: &[Listed]) -> Vec<Row<'_>> {
    listed
        .iter()
        .map(|m| Row { card: &m.card, paths: m.card.endpoints.iter().map(|e| endpoint_path(*e)).collect() })
        .collect()
}

async fn show(site: &Arc<Site>, name: &str, asked: &Asked) -> Response {
    let mut look = site.look(asked).await;
    let facts = Arc::clone(&look.facts);
    let book = match site.book(&facts).await {
        Ok(book) => book,
        Err(error) => return site.broken(&error, asked.around()),
    };
    let Some(doc) = book.page(name) else {
        if facts.withheld.contains(path(name).as_str()) {
            return site.trouble(Trouble::NotYet, asked.around());
        }
        return site.trouble(Trouble::NotFound, asked.around());
    };
    let picked = choice(asked.word("lang"));
    if let Some(id) = picked {
        remember(&mut look, id, site.config.site.is_https());
    }
    let language = picked.or_else(|| cookie(&asked.headers, LANGUAGE).and_then(choice));
    let open = doc.parts.iter().map(|part| match part {
        super::book::Part::Code { sample } => sample.chosen(language),
        _ => 0,
    });
    let (before, after) = book.beside(name);
    let shown = Shown {
        doc,
        groups: book.groups(),
        before,
        after,
        canonical: format!("{}{}", facts.site, doc.path),
        open: open.collect(),
        q: "",
        tables: tables(name, &facts, &book, asked),
    };
    site.show(look, &doc.title, "site/docs/page.html", &shown)
}

fn tables<'a>(name: &str, facts: &'a Facts, book: &'a Book, asked: &Asked) -> Tables<'a> {
    match name {
        "models" => Tables {
            listed: rows(&facts.listed),
            date: &facts.date,
            estimate: Estimate::new(&facts.listed, asked),
            ..Tables::default()
        },
        "errors" => Tables { errors: errors(), in_stream: super::tables::IN_STREAM, ..Tables::default() },
        "changelog" => Tables { changes: &book.changes, ..Tables::default() },
        _ => Tables::default(),
    }
}

fn remember(look: &mut Look, id: &'static str, is_https: bool) {
    let secure = if is_https { "; Secure" } else { "" };
    let cookie = format!("{LANGUAGE}={id}; Path=/; Max-Age=31536000; SameSite=Lax{secure}");
    if let Ok(cookie) = HeaderValue::from_str(&cookie) {
        look.set_cookies.push(cookie);
    }
}

/// What so many requests a day cost with one model.
#[derive(Serialize)]
struct Estimate {
    model: String,
    requests: u64,
    tokens_in: u64,
    tokens_out: u64,
    each_idr_micro: Micros,
    day: Sum,
    /// Thirty days.
    month: Sum,
}

/// A sum of many requests. Above the largest amount that we calculate with it only says that it is more.
#[derive(Serialize)]
struct Sum {
    idr_micro: Micros,
    is_more: bool,
}

impl Estimate {
    /// `None` without a model: there is nothing to calculate with.
    fn new(listed: &[Listed], asked: &Asked) -> Option<Self> {
        let model = listed
            .iter()
            .find(|m| m.card.id == asked.word("model"))
            .or_else(|| crate::offer::examples(listed).small)
            .or(listed.first())?;
        // Dots and spaces between digits are welcome; what is no number at all is the example.
        let number = |name: &str, example: u64, most: u64| {
            let digits: String = asked.word(name).chars().filter(char::is_ascii_digit).take(12).collect();
            digits.parse().unwrap_or(example).min(most)
        };
        let requests = number("requests", 100, 1_000_000);
        let (tokens_in, tokens_out) = (number("tokens_in", 2_000, 10_000_000), number("tokens_out", 600, 10_000_000));
        let each = model.cost(tokens_in, tokens_out);
        let times = |n: u64| {
            let all = i64::try_from(i128::from(each.get()) * i128::from(n)).map_or(Micros::new(i64::MAX), Micros::new);
            Sum { idr_micro: all.min(blance_money::MAX_AMOUNT), is_more: all > blance_money::MAX_AMOUNT }
        };
        Some(Self {
            model: model.card.id.clone(),
            requests,
            tokens_in,
            tokens_out,
            each_idr_micro: each,
            day: times(requests),
            month: times(requests * 30),
        })
    }
}

#[derive(Serialize)]
struct Results<'a> {
    q: &'a str,
    found: Vec<Found>,
    groups: Vec<Group<'a>>,
}

/// `/docs/search?q=`. Somebody who types exactly the code of an error lands on its row.
pub(crate) async fn search(State(site): State<Arc<Site>>, asked: Asked) -> Response {
    let look = site.look(&asked).await;
    let book = match site.book(&look.facts).await {
        Ok(book) => book,
        Err(error) => return site.broken(&error, asked.around()),
    };
    let mut q: String = asked.word("q").trim().chars().take(100).collect();
    // A key that was pasted by mistake neither comes back on the page nor stays in the address.
    if q.len() > 24 && q.starts_with("sk-") {
        if asked.word("list").is_empty() {
            return (StatusCode::SEE_OTHER, [(header::LOCATION, "/docs/search")]).into_response();
        }
        q.clear();
    }
    // The script asks with every letter and shows a list; only a form that is sent leads away.
    if asked.word("list").is_empty()
        && let Some(href) = book.index.error(&q)
    {
        let to = HeaderValue::from_str(href).unwrap_or_else(|_| HeaderValue::from_static("/docs/errors"));
        return (StatusCode::SEE_OTHER, [(header::LOCATION, to)]).into_response();
    }
    let found = book.index.find(&q);
    let title = if q.is_empty() { "Search the docs".to_owned() } else { format!("{q}, search in the docs") };
    let mut response =
        site.show(look, &title, "site/docs/search.html", Results { q: &q, found, groups: book.groups() });
    response.headers_mut().insert("x-robots-tag", HeaderValue::from_static("noindex"));
    response
}
