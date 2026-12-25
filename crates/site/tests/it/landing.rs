//! The first page for different visitors.

use blance_ui::{Assets, Source, check};
use serde_json::json;

use crate::common::{Plan, set};

fn plain(html: &str) -> String {
    check::reading(html).replace('\u{a0}', " ")
}

#[tokio::test]
async fn par_169_the_promise_and_the_key_at_its_cap() {
    let page = plain(&Plan::default().open().await.get("/").await.text());
    for words in [
        "No key can spend past its cap.",
        "nightly-reports. Stopped at its cap. Rp 360 left.",
        "Refused, not charged",
        "Example key",
    ] {
        assert!(page.contains(words), "{words}\n{page}");
    }
}

#[tokio::test]
async fn par_172_amounts_follow_the_prices_of_today() {
    let service = Plan::default().open().await;
    let page = plain(&service.get("/").await.text());
    // claude-sonnet: 2.705 × 48.900 + 1.313 × 244.500 = Rp 453,30, as on Home; gpt-5-mini Rp 19,45; the open request
    // has 3.906 in and 1.100 out = Rp 459,95.
    for words in [
        "About 220 answers",
        "Rp 453 each",
        "About 5.140 answers",
        "Rp 19,45 each",
        "claude-sonnet-5-6 Rp 48.900 in, Rp 244.500 out",
        "Rp 459,95",
        "3.906 input tokens × Rp 48.900 per 1M",
    ] {
        assert!(page.contains(words), "{words}\n{page}");
    }
    // A model that is switched off is named nowhere.
    service.db.sql("UPDATE models SET state = 'off' WHERE slug IN ('gpt-5-mini', 'claude-sonnet-5-6')").await;
    let page = service.get("/").await.text();
    assert!(!page.contains("gpt-5-mini") && !page.contains("claude-sonnet-5-6") && page.contains("deepseek-chat"));
}

#[tokio::test]
async fn par_174_crypto_is_named_only_where_it_is_allowed() {
    let page = async |country| Plan { crypto: true, country, ..Plan::default() }.open().await.get("/").await.text();
    assert!(page(Some("SG")).await.contains("USDT"));
    for country in [Some("ID"), None] {
        let html = page(country).await;
        assert!(!html.contains("USDT") && !html.to_lowercase().contains("crypto"), "{country:?}");
    }
}

#[tokio::test]
async fn par_175_the_buttons_lead_where_this_visitor_can_go() {
    let open = Plan::default().open().await.get("/").await.text();
    assert!(open.contains("href=\"/signup\">Get an API key</a>"));
    let closed = Plan { closed: true, ..Plan::default() }.open().await.get("/").await.text();
    assert!(closed.contains("href=\"/login\">Sign in</a>") && closed.contains(">Request an account</a>"));
    let known = Plan { signed_in: true, ..Plan::default() }.open().await;
    let html = known.ask("GET", "/", &[("cookie", "__Host-session=x")]).await.text();
    assert!(
        html.contains("href=\"/app/keys/new\">Create a key</a>") && html.contains("href=\"/app/money?amount=100000\"")
    );
    let off = Plan { bank: false, ..Plan::default() }.open().await;
    set(&off.db, "brand.sales_url", json!("https://wa.me/620000")).await;
    let html = off.get("/").await.text();
    assert!(
        html.contains("href=\"https://wa.me/620000\">Contact us to buy credit</a>") && !html.contains("gold-block")
    );
}

/// PAR-168
#[tokio::test]
async fn prices_can_be_searched_without_a_script() {
    let service = Plan::default().open().await;
    let page = service.get("/?q=anthropic+opus").await.text();
    assert_eq!(page.matches("<tr data-words").count(), 1);
    assert!(page.contains("value=\"anthropic opus\""));
    let none = service.get("/?q=%3Cb%3E").await.text();
    assert_eq!(none.matches("<tr data-words").count(), 0);
    assert!(none.contains("No model with this name") && none.contains("value=\"&lt;b&gt;\""));
}

#[tokio::test]
async fn an_unknown_country_does_not_see_what_is_not_sold_everywhere() {
    let service = Plan { country: None, ..Plan::default() }.open().await;
    service.db.sql("UPDATE providers SET countries = '[\"ID\"]' WHERE name = 'Anthropic'").await;
    let page = service.get("/").await.text();
    assert!(!page.contains("claude-opus-5-6") && page.contains("gpt-5-mini"));
}

#[tokio::test]
async fn the_real_accounts_answer_at_the_door() {
    let service = Plan { accounts: true, ..Plan::default() }.open().await;
    let page = service.ask("GET", "/", &[("cookie", "__Host-session=nonsense")]).await;
    assert_eq!((page.status, page.header("set-cookie")), (200, ""));
    // Mail is not set up here, so nobody can make an account.
    assert!(page.text().contains("Request an account"));
}

#[tokio::test]
async fn the_first_page_is_light_and_asks_nobody_else() {
    let html = Plan { crypto: true, country: Some("SG"), ..Plan::default() }.open().await.get("/").await.text();
    let assets = Assets::new(blance_site::STATIC, Source::Embedded).all();
    let used: Vec<_> = assets.iter().filter(|a| html.contains(&a.address) && !a.name.ends_with(".woff2")).collect();
    assert!(used.len() >= 5, "{:?}", used.iter().map(|a| &a.name).collect::<Vec<_>>());
    let weight = check::weight(used.iter().map(|a| a.body.as_ref()).chain([html.as_bytes()]));
    assert!(weight < 60_000, "{weight} bytes");
    println!("the first page weighs {weight} bytes, {} of them the page", check::weight([html.as_bytes()]));
    for part in ["src=\"http", "url(http", "//fonts"] {
        assert!(!html.contains(part), "{part}");
    }
}
