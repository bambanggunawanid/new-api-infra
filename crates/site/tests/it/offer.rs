//! The public pages against the service behind them: what is sold, for how much, where, and what clients read.

use blance_testkit::{Browser, Look};
use blance_ui::check;
use serde_json::json;

use crate::common::{Plan, Service};

fn plain(html: &str) -> String {
    check::reading(html).replace('\u{a0}', " ")
}

const DAY: i64 = 86_400_000;

async fn price(service: &Service, slug: &str, starts_at: i64, columns: &str, values: &str) {
    let sql = format!(
        "INSERT INTO prices (model_id, starts_at, {columns}, created_at, created_by)
         SELECT id, {starts_at}, {values}, 0, 'operator:test' FROM models WHERE slug = '{slug}'"
    );
    assert_eq!(service.db.sql(sql).await, 1);
}

/// 20-relay.md 5.2: Messages for other makers is not offered, and Responses only where the provider has it. The presets of
/// all makers except OpenAI and Anthropic say `endpoints = ["chat"]`.
#[tokio::test]
async fn the_price_list_names_only_endpoints_that_answer() {
    let service = Plan::default().open().await;
    let provider = service
        .db
        .provider_with("Google Gemini", |new| {
            (new.wire, new.preset, new.options) = ("openai", "gemini".into(), json!({"endpoints": ["chat"]}));
        })
        .await;
    service.db.model_with("gemini-flash", provider, |new| new.maker = "Google".into()).await;
    let md = service.get("/docs/models.md").await.text();
    let row = md.lines().find(|l| l.contains("`gemini-flash`")).unwrap().to_owned();
    assert!(!row.contains("/v1/responses") && !row.contains("/v1/messages"), "{row}");
}

/// A model that begins tomorrow is nowhere, and a new price of tomorrow is announced but not charged.
#[tokio::test]
async fn a_model_and_a_price_of_tomorrow_are_not_sold_today() {
    let service = Plan::default().open().await;
    let now = service.db.store.now().get();
    service
        .db
        .write(move |tx| {
            tx.execute(
                "INSERT INTO models (slug, name, maker, kind, context_tokens, max_output, default_output, created_at, updated_at)
                 VALUES ('claude-tomorrow', 'claude-tomorrow', 'Anthropic', 'chat', 200000, 64000, 32000, 0, 0)",
                [],
            )?;
            let id = tx.last_insert_rowid();
            tx.execute(
                "INSERT INTO prices (model_id, starts_at, input, output, write_5m, write_1h, read, created_at, created_by)
                 VALUES (?1, ?2, 10, 20, 10, 10, 1, 0, 'operator:test')",
                (id, now + DAY),
            )?;
            tx.execute("INSERT INTO routes (model_id, provider_id, upstream_model) SELECT ?1, min(id), 'x' FROM providers", [id])?;
            tx.execute("UPDATE models SET state = 'on' WHERE id = ?1", [id])?;
            Ok(())
        })
        .await;
    price(&service, "gpt-5-mini", now + DAY, "input, output, write_5m, write_1h, read", "9999, 19999, 9999, 9999, 99")
        .await;
    let every = ["/", "/docs/models", "/docs/models.md", "/docs/changelog", "/docs/changelog.md", "/docs/quickstart"];
    for path in every {
        let text = plain(&service.get(path).await.text());
        assert!(!text.contains("claude-tomorrow"), "{path}");
        assert!(path.contains("changelog") || !text.contains("9.999"), "{path}");
    }
    let log = plain(&service.get("/docs/changelog").await.text());
    assert!(log.contains("New price from this day on. Input Rp 9.999"), "{log}");
    service.db.clock.advance(std::time::Duration::from_secs(86_400 + 5));
    for path in ["/", "/docs/models", "/docs/models.md"] {
        let text = plain(&service.get(path).await.text());
        assert!(text.contains("claude-tomorrow") && text.contains("9.999"), "{path} a day later");
    }
}

/// While somebody types, a model that is sold must not be said to be missing.
#[tokio::test]
async fn the_search_on_the_first_page_finds_every_model_that_is_sold() {
    let Some(browser) = Browser::start().await else { return };
    let service = Plan::default().open().await;
    let provider = service.db.provider("Many", "http://localhost:1", "k").await;
    for n in 0..10 {
        service.db.model(&format!("zeta-{n:02}"), provider).await;
    }
    assert!(service.get("/?q=zeta-09").await.text().contains("<code>zeta-09</code>"), "the server finds it");
    let server = service.on_a_port().await;
    let page = browser.page(Look::desktop()).await;
    page.goto(&format!("{}/", server.url())).await;
    page.type_text("[data-filter]", "zeta-09").await;
    let says = page.run("(e => e.hidden ? '' : e.textContent)(document.getElementById('price-rows-none'))").await;
    assert_eq!(says, json!(""), "it is sold, and Enter would find it");
}

/// 60-clients.md 7.1.
#[tokio::test]
async fn clients_7_1_the_file_for_clients_is_never_kept() {
    let answer = Plan::default().open().await.get("/.well-known/blance.json").await;
    assert_eq!(answer.header("cache-control"), "no-store");
}

/// 35-security.md 2: what somebody may use depends on the country, so nobody in between may keep it for others.
#[tokio::test]
async fn a_text_that_depends_on_the_country_is_not_kept_for_everybody() {
    let texts = async |country| {
        let service = Plan { country, ..Plan::default() }.open().await;
        service.db.sql("UPDATE providers SET countries = '[\"ID\"]' WHERE name = 'Anthropic'").await;
        let answer = service.get("/docs/models.md").await;
        (answer.text().contains("claude-opus-5-6"), answer.header("cache-control").to_owned())
    };
    let (here, there) = (texts(Some("ID")).await, texts(Some("CN")).await);
    assert_eq!((here.0, there.0), (true, false));
    assert!(!here.1.contains("public"), "{}", here.1);
}

/// `<page>.md` says what the page says.
#[tokio::test]
async fn the_markdown_has_the_prices_and_marks_of_the_page() {
    let service = Plan::default().open().await;
    let now = service.db.store.now().get();
    let _ = service
        .db
        .sql(format!("UPDATE models SET retires_at = {} WHERE slug = 'claude-opus-5-6'", now + 20 * DAY))
        .await;
    let html = plain(&service.get("/docs/models").await.text());
    let md = service.get("/docs/models.md").await.text().replace('\u{a0}', " ");
    let mut missing = Vec::new();
    for words in ["Rp 163.000", "12 Jan 2027"] {
        assert!(html.contains(words), "{words}");
        if !md.contains(words) {
            missing.push(words);
        }
    }
    let errors = service.get("/docs/errors.md").await.text();
    let row = errors.lines().find(|l| l.contains("`scope_missing`")).unwrap();
    if !row.contains("Account API") {
        missing.push("Account API");
    }
    assert!(missing.is_empty(), "only on the page: {missing:?}");
}

/// Everything is paused for an hour: the page still has to make sense.
#[tokio::test]
async fn a_paused_service_does_not_point_at_a_list_that_is_not_there() {
    let service = Plan::default().open().await;
    let now = service.db.store.now().get();
    let _ = service.db.sql(format!("INSERT INTO switches (scope, target, reason, stop_running, set_by, set_at) VALUES ('all', '', 'upkeep', 0, 'operator:test', {now})")).await;
    let html = service.get("/").await.text();
    let page = plain(&html);
    assert!(
        html.contains("request-row is-example")
            || !page.contains("Example requests, newest first. The second one is open."),
        "{page}"
    );
}

/// On the real address the pages with an open question are withheld. Pages that are published must not lead there.
#[tokio::test]
async fn no_published_page_leads_to_a_withheld_one() {
    let service = Plan { site: "https://blance.example", ..Plan::default() }.open().await;
    let map = service.get("/sitemap.xml").await.text();
    let pages: Vec<String> =
        map.split("<loc>https://blance.example").skip(1).map(|s| s.split('<').next().unwrap().to_owned()).collect();
    let mut dead = std::collections::BTreeMap::<String, Vec<String>>::new();
    let mut known = std::collections::HashMap::<String, u16>::new();
    for page in &pages {
        let answer = service.get(page).await;
        assert_eq!(answer.status, 200, "{page}");
        for link in answer.text().split("href=\"").skip(1).map(|s| s.split(['"', '#', '?']).next().unwrap().to_owned())
        {
            let ours = link == "/" || ["/docs/", "/apps", "/terms", "/privacy"].iter().any(|p| link.starts_with(p));
            if ours && !known.contains_key(&link) {
                known.insert(link.clone(), service.get(&link).await.status);
            }
            if ours && known[&link] == 404 {
                let from = dead.entry(link).or_default();
                if !from.contains(page) {
                    from.push(page.clone());
                }
            }
        }
    }
    assert!(dead.is_empty(), "{} pages in the map\n{dead:#?}", pages.len());
}

/// Accounts can be made by the team only: the documentation says so too, or says nothing about making one.
#[tokio::test]
async fn the_quickstart_does_not_promise_a_sign_up_that_is_closed() {
    let service = Plan { closed: true, bank: false, ..Plan::default() }.open().await;
    let page = plain(&service.get("/docs/quickstart").await.text());
    let landing = plain(&service.get("/").await.text());
    assert!(landing.contains("New accounts are created by our team at the moment"));
    assert!(!page.contains("[Create an account](/signup) with your e-mail address. We send a code"), "{page}");
}

/// The estimate is a true number, or it says that it is more.
#[tokio::test]
async fn an_estimate_is_never_cut_without_a_word() {
    let service = Plan::default().open().await;
    let ask = "/docs/models?model=claude-opus-5-6&requests=10.000&tokens_in=1.000.000&tokens_out=64.000";
    let page = plain(&service.get(ask).await.text());
    // 81.500 + 64.000 x 407.500 / 1M = Rp 107.580 for one, 1.075.800.000 a day, 32.274.000.000 in 30 days.
    assert!(page.contains("Rp 107.580"), "{page}");
    assert!(page.contains("more than Rp 1.000.000.000 in 30 days"), "it is Rp 32.274.000.000: {page}");
    assert!(page.contains("more than Rp 1.000.000.000 a day, Rp 107.580"), "{page}");
}

/// A question mark at the end of a question must not hide the section that answers it.
#[tokio::test]
async fn a_search_does_not_stumble_over_a_question_mark() {
    let service = Plan::default().open().await;
    let found = async |q: &str| {
        service.get(&format!("/docs/search?list=1&q={q}")).await.text().contains("/docs/billing#what-is-held")
    };
    assert!(found("what+is+held").await);
    assert!(found("what+is+held%3F").await, "with a question mark nothing is found");
}

/// Cached input of a long prompt has a price of its own and is charged with it, so it has to stand somewhere.
#[tokio::test]
async fn every_price_that_is_charged_is_published() {
    let service = Plan::default().open().await;
    let now = service.db.store.now().get();
    let columns = "input, output, write_5m, write_1h, read, long_over, long_input, long_output, long_write_5m, long_write_1h, long_read";
    price(
        &service,
        "gpt-5-mini",
        now - 1,
        columns,
        "2000, 9000, 2500, 4000, 200, 272000, 4100, 13500, 5300, 8700, 410",
    )
    .await;
    for path in ["/docs/models", "/docs/models.md"] {
        let page = plain(&service.get(path).await.text());
        assert!(page.contains("Rp 4.100") && page.contains("Rp 13.500"), "{path}");
        let missing: Vec<&str> = ["Rp 5.300", "Rp 8.700", "Rp 410"].into_iter().filter(|p| !page.contains(p)).collect();
        assert!(missing.is_empty(), "{path}: {missing:?}");
    }
}
