//! Rules that hold for every page: it renders in every state, keeps the rules of the design system, links to nothing that
//! is not there, and trouble has a page of its own.

use std::collections::{BTreeMap, BTreeSet};

use blance_site::{Around, TEMPLATES, Trouble};
use blance_ui::check;
use scraper::{Html, Selector};

use crate::common::{Plan, Service};

/// Addresses that other crates serve.
const ELSEWHERE: [&str; 5] = ["/app", "/login", "/signup", "/forgot", "/assets/"];

const PAGES: [&str; 26] = [
    "/",
    "/?q=opus",
    "/apps",
    "/terms",
    "/privacy",
    "/docs/",
    "/docs/quickstart",
    "/docs/authentication",
    "/docs/sdks",
    "/docs/coding-tools",
    "/docs/models",
    "/docs/chat-completions",
    "/docs/messages",
    "/docs/responses",
    "/docs/embeddings",
    "/docs/streaming",
    "/docs/errors",
    "/docs/limits",
    "/docs/billing",
    "/docs/command-line",
    "/docs/desktop",
    "/docs/telegram",
    "/docs/account-api",
    "/docs/changelog",
    "/docs/support",
    "/docs/search?q=cap",
];

fn all<'a>(page: &'a Html, css: &str, attribute: &str) -> Vec<&'a str> {
    let selector = Selector::parse(css).unwrap();
    page.select(&selector).filter_map(|e| e.value().attr(attribute)).collect()
}

/// What breaks a rule. The first page has a title of its own: its brand stands in front. Code keeps its ordinary spaces,
/// because people copy it.
fn wrong(html: &str) -> Vec<String> {
    let is_meant = |w: &String| w.contains("is not \"Page · Brand\"") || w.contains("in <code");
    check::page(html).into_iter().filter(|w| !is_meant(w)).collect()
}

#[test]
fn every_template_is_listed() {
    let wrong = check::folder(&TEMPLATES);
    let wrong: Vec<_> = wrong.iter().filter(|w| !w.contains("has no sample")).collect();
    assert_eq!(wrong, Vec::<&String>::new());
}

#[tokio::test]
async fn every_page_keeps_the_rules_in_every_state() {
    let plans = [
        Plan { crypto: true, country: Some("SG"), ..Plan::default() },
        Plan { models: false, bank: false, closed: true, ..Plan::default() },
        Plan { signed_in: true, ..Plan::default() },
        Plan { bank: false, crypto: true, country: Some("SG"), ..Plan::default() },
    ];
    let mut found = BTreeSet::new();
    for (n, plan) in plans.into_iter().enumerate() {
        let service = plan.open().await;
        for path in PAGES {
            let answer = service.ask("GET", path, &[("cookie", "__Host-session=x")]).await;
            assert_eq!(answer.status, 200, "{path} in state {n}");
            assert!(answer.header("content-security-policy").contains("default-src 'none'"), "{path}");
            found.extend(wrong(&answer.text()).into_iter().map(|w| format!("{path} in state {n}: {w}")));
        }
    }
    assert!(found.is_empty(), "{found:#?}");
}

#[tokio::test]
async fn e35_every_link_and_every_anchor_leads_somewhere() {
    let service = Plan { crypto: true, country: Some("SG"), ..Plan::default() }.open().await;
    let mut asked: BTreeSet<String> = BTreeSet::new();
    let mut places: BTreeMap<String, (u16, BTreeSet<String>)> = BTreeMap::new();
    let mut dead = Vec::new();
    for path in PAGES {
        let page = Html::parse_document(&service.get(path).await.text());
        for href in all(&page, "a[href]", "href") {
            let href = if href.starts_with(['#', '?']) {
                format!("{}{href}", path.split('?').next().unwrap())
            } else {
                href.to_owned()
            };
            let is_known = ELSEWHERE.iter().any(|e| href.starts_with(e)) && !href.starts_with("/apps");
            if !href.starts_with('/') || is_known || !asked.insert(href.clone()) {
                continue;
            }
            let (to, anchor) = href.split_once('#').unwrap_or((&href, ""));
            if !places.contains_key(to) {
                let answer = service.get(to).await;
                let ids = (answer.status == 200 && answer.header("content-type").starts_with("text/html")).then(|| {
                    let page = Html::parse_document(&answer.text());
                    all(&page, "[id]", "id").into_iter().map(str::to_owned).collect()
                });
                places.insert(to.to_owned(), (answer.status, ids.unwrap_or_default()));
            }
            let (status, ids): &(u16, BTreeSet<String>) = &places[to];
            if *status != 200 {
                dead.push(format!("{path}: {href} answers {status}"));
            } else if !anchor.is_empty() && !ids.contains(anchor) {
                dead.push(format!("{path}: {href} has no such place"));
            }
        }
    }
    assert!(asked.len() > 100, "{}", asked.len());
    assert_eq!(dead, Vec::<String>::new());
}

#[tokio::test]
async fn trouble_has_its_own_page_with_what_happened_and_what_to_do() {
    let service = Plan::default().open().await;
    for what in Trouble::ALL {
        let response = service
            .site
            .trouble(what, Around { request_id: Some("req_1"), again: Some("/docs/"), ..Around::default() });
        assert_eq!(response.status(), what.status());
        let body = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let html = String::from_utf8(body.to_vec()).unwrap();
        assert_eq!(wrong(&html), Vec::<String>::new(), "{what:?}");
        assert!(html.contains("req_1") && html.contains("class=\"button\""), "{what:?}");
    }
}

#[tokio::test]
async fn a_bare_status_becomes_a_page_and_programs_keep_their_answers() {
    let service = Plan::default().open().await;
    let missing = service.get("/nothing/here").await;
    assert_eq!(missing.status, 404);
    assert!(missing.text().contains("Page not found") && missing.text().contains("Go to the home page"));
    let known = service.ask("GET", "/nothing", &[("cookie", "__Host-session=x; theme=dark")]).await.text();
    assert!(known.contains("data-theme=\"dark\"") && known.contains("href=\"/app\"") && known.contains("/app/find"));
    let method = service.ask("POST", "/terms", &[]).await;
    assert_eq!((method.status, method.header("allow")), (405, "GET,HEAD"));
    assert!(method.text().contains("does not accept this"));
    let api = service.get("/api/v1/nothing").await;
    assert!(api.body.is_empty(), "a program gets no page");
    assert_eq!(service.ask("HEAD", "/", &[]).await.status, 200);
}

#[tokio::test]
async fn terms_are_closed_until_the_owner_is_named_and_then_no_text_waits_for_anybody() {
    let open = |operator| Plan { operator, site: "https://blance.example", ..Plan::default() }.open();
    for operator in [false, true] {
        let service: Service = open(operator).await;
        for path in ["/terms", "/privacy"] {
            let page = service.get(path).await;
            assert_eq!(page.status, if operator { 200 } else { 404 }, "{path}");
            assert_eq!(page.text().contains("not published yet"), !operator);
            assert!(!page.text().contains("[OWNER"), "{path}");
        }
        let map = service.get("/sitemap.xml").await.text();
        assert_eq!(map.contains("/terms"), operator, "{map}");
        assert_eq!(service.get("/docs/changelog").await.status, 200);
        let left = service.site.unfinished();
        assert_eq!(left.iter().any(|l| l.contains("company")), !operator);
        assert!(!operator || left.iter().all(|l| !l.contains("a text waits")), "{left:?}");
    }
}

#[tokio::test]
async fn the_docs_name_the_questions_to_a_model_only_when_the_bot_answers_them() {
    for bot_chat in [false, true] {
        let service = Plan { bot_chat, ..Plan::default() }.open().await;
        let page = service.get("/docs/telegram").await.text();
        assert_eq!(page.contains("id=\"ask-a-model\""), bot_chat);
        assert_eq!(page.contains("<code>/model</code>"), bot_chat);
        assert_eq!(page.contains("does not answer questions with a model"), !bot_chat);
    }
}

#[tokio::test]
async fn old_addresses_lead_to_the_new_ones() {
    let service = Plan::default().open().await;
    for (from, to) in [
        ("/terms.html", "/terms"),
        ("/privacy.html", "/privacy"),
        ("/docs", "/docs/"),
        ("/docs/index", "/docs/"),
        ("/docs/quickstart/", "/docs/quickstart"),
        ("/docs/errors/index.html", "/docs/errors"),
        ("/docs/%2F%2Fevil.example/", "/docs/"),
    ] {
        let answer = service.get(from).await;
        assert_eq!((answer.status, answer.header("location")), (308, to), "{from}");
    }
}

#[tokio::test]
async fn a_missing_page_of_the_docs_offers_a_search() {
    let service = Plan::default().open().await;
    let docs = service.get("/docs/rate-limits").await;
    let html = docs.text();
    assert_eq!(docs.status, 404);
    assert!(html.contains("action=\"/docs/search\"") && html.contains("value=\"rate limits\""), "{html}");
    assert!(
        html.contains(">All pages of the docs</a>") && !service.get("/nothing").await.text().contains("/docs/search")
    );
}

#[tokio::test]
async fn programs_that_do_not_exist_are_linked_from_nowhere() {
    let service = Plan::default().open().await;
    for path in ["/", "/docs/", "/terms"] {
        assert!(!service.get(path).await.text().contains("href=\"/apps\""), "{path}");
    }
    let (_server, folder, key) = crate::common::downloads("1.4.0").await;
    let service = Plan { downloads: Some((folder, key)), ..Plan::default() }.open().await;
    service.site.read_downloads().await.unwrap();
    for path in ["/", "/docs/", "/terms"] {
        assert!(service.get(path).await.text().contains("href=\"/apps\""), "{path}");
    }
    let apps = blance_ui::check::reading(&service.get("/apps").await.text());
    assert!(apps.contains("Your account in the terminal and on the desktop."), "{apps}");
}

#[tokio::test]
async fn somebody_new_finds_the_way_in_on_every_page() {
    let open = Plan::default().open().await;
    let closed = Plan { closed: true, ..Plan::default() }.open().await;
    for path in ["/", "/docs/", "/docs/errors", "/apps", "/terms"] {
        let top = async |service: &Service| {
            let html = service.get(path).await.text();
            html.split("</header>").next().unwrap().to_owned()
        };
        assert!(top(&open).await.contains("href=\"/signup\">Get an API key</a>"), "{path}");
        let shut = top(&closed).await;
        assert!(!shut.contains("/signup") && shut.contains(">Sign in</a>"), "{path}");
    }
}
