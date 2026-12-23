//! The pages in a real browser: with and without scripts, on narrow screens, in both themes.

use blance_testkit::{Browser, Look, Page};
use serde_json::json;

use crate::common::Plan;

const PAGES: [&str; 8] =
    ["/", "/docs/", "/docs/quickstart", "/docs/models", "/docs/errors", "/docs/search?q=cap", "/apps", "/terms"];

async fn is_visible(page: &Page, css: &str) -> bool {
    page.run(&format!("getComputedStyle(document.querySelector({})).visibility === 'visible'", json!(css))).await
        == json!(true)
}

#[tokio::test]
async fn nothing_is_wider_than_the_screen_and_nothing_is_reported() {
    let Some(browser) = Browser::start().await else { return };
    let service = Plan { crypto: true, country: Some("SG"), ..Plan::default() }.open().await;
    let server = service.on_a_port().await;
    for look in
        [Look::size(320, 700), Look::size(768, 900).dark(), Look::desktop(), Look::size(1_024, 800).without_script()]
    {
        let page = browser.page(look.clone()).await;
        for path in PAGES {
            page.goto(&format!("{}{path}", server.url())).await;
            assert!(!page.scrolls_sideways().await, "{path} at {}", look.width);
        }
        page.assert_clean().await;
        page.close().await;
    }
}

#[tokio::test]
async fn the_example_key_shows_the_moment_that_was_chosen_and_stands_still_with_less_motion() {
    let Some(browser) = Browser::start().await else { return };
    let server = Plan::default().open().await.on_a_port().await;
    let still = browser.page(Look::desktop().less_motion().without_script()).await;
    still.goto(&format!("{}/", server.url())).await;
    assert_eq!(still.count(".moment").await, 3);
    assert!(is_visible(&still, ".moment.is-3").await && !is_visible(&still, ".moment.is-1").await);
    let page = browser.page(Look::desktop()).await;
    page.goto(&format!("{}/", server.url())).await;
    let moves = "document.querySelector('.scene').getAnimations({subtree: true}).length";
    assert!(page.run(moves).await.as_u64().unwrap() > 10, "requests arrive");
    let end = "Math.max(...document.getAnimations().map(a => a.effect.getComputedTiming().endTime))";
    let end = page.run(end).await.as_f64().unwrap();
    assert!(end < 4_500.0, "the refusal stands after {end} ms: nobody waits longer for it");
    page.click(".moments label:nth-of-type(2)").await;
    assert!(is_visible(&page, ".moment.is-2").await && !is_visible(&page, ".moment.is-3").await);
    assert_eq!(page.run(moves).await, json!(0), "a choice ends the motion");
    page.click(".moments label:nth-of-type(3)").await;
    assert!(is_visible(&page, ".moment.is-3").await && is_visible(&page, ".queue").await);
}

#[tokio::test]
async fn a_language_is_chosen_for_every_block_and_every_page() {
    let Some(browser) = Browser::start().await else { return };
    let server = Plan::default().open().await.on_a_port().await;
    let page = browser.page(Look::desktop()).await;
    page.goto(&format!("{}/docs/quickstart", server.url())).await;
    page.click("[data-lang='python-anthropic']").await;
    let open = "[...document.querySelectorAll('.sample [aria-current]')].map(e => e.dataset.lang).join(' ')";
    let shown = page.run(open).await;
    assert!(shown.as_str().unwrap().matches("python-anthropic").count() >= 3, "{shown}");
    assert_eq!(page.count(".sample-text:not([hidden])").await, page.count(".sample").await);
    page.goto(&format!("{}/docs/messages", server.url())).await;
    assert!(page.run(open).await.as_str().unwrap().contains("python-anthropic"), "the server remembers it");
    page.assert_clean().await;
}

#[tokio::test]
async fn the_search_answers_while_somebody_types() {
    let Some(browser) = Browser::start().await else { return };
    let server = Plan::default().open().await.on_a_port().await;
    let page = browser.page(Look::desktop()).await;
    page.goto(&format!("{}/docs/", server.url())).await;
    page.press("/").await;
    page.type_text("[data-search]", "credit_reserved").await;
    page.wait_for(".found-now a.is-first").await;
    assert_eq!(page.attribute(".found-now a.is-first", "href").await.as_deref(), Some("/docs/errors#credit_reserved"));
    page.press("Enter").await;
    page.wait_for_url("/docs/errors#credit_reserved").await;
    page.click("[data-search]").await;
    page.type_text("[data-search]", "cap").await;
    page.wait_for(".found-now a.is-first").await;
    page.press("Escape").await;
    page.wait_until_gone(".found-now:not([hidden])").await;
    page.assert_clean().await;
}

#[tokio::test]
async fn the_price_list_follows_what_is_typed() {
    let Some(browser) = Browser::start().await else { return };
    let server = Plan::default().open().await.on_a_port().await;
    let page = browser.page(Look::desktop()).await;
    page.goto(&format!("{}/", server.url())).await;
    page.type_text("[data-filter]", "open mini").await;
    assert_eq!(page.count("#price-rows tr:not([hidden])").await, 1);
    page.type_text("[data-filter]", "x").await;
    assert!(page.text("#price-rows-none:not([hidden])").await.contains("No model with this name"));
    page.assert_clean().await;
}

#[tokio::test]
async fn every_sample_shows_its_copy_button() {
    let Some(browser) = Browser::start().await else { return };
    let server = Plan::default().open().await.on_a_port().await;
    let page = browser.page(Look::size(1_024, 800)).await;
    page.goto(&format!("{}/docs/coding-tools", server.url())).await;
    let hidden = "[...document.querySelectorAll('.sample-text:not([hidden]) .button')].filter(b => !b.checkVisibility({opacityProperty: true})).length";
    assert_eq!(page.run(hidden).await, json!(0));
    assert!(page.count(".sample-text:not([hidden]) .button").await > 10);
}
