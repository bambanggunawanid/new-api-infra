//! The pages of Home, keys, requests and finding in a real browser: four sizes, light and dark, with and without scripts.

use blance_testkit::{Browser, Look};

use crate::stage::Stage;

async fn walk(pages: &[(&str, &str)]) {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::with_sample().await;
    let page = stage.page(&browser, Look::desktop(), Some("rina")).await;
    let sample = stage.sample.as_ref().unwrap();
    let refused: String = stage
        .db
        .one("SELECT last_request FROM refusals WHERE code = 'api_key_spend_limit_exceeded' ORDER BY last_at DESC LIMIT 1")
        .await;
    let done: String = stage
        .db
        .one("SELECT public_id FROM requests WHERE state = 'ok' AND tokens_read > 0 ORDER BY started_at DESC LIMIT 1")
        .await;
    for (name, path) in pages {
        let path = path
            .replace("BATCH", &sample.batch.id.to_string())
            .replace("PRODUCTION", &sample.production.id.to_string())
            .replace("REFUSED", &refused)
            .replace("DONE", &done);
        stage.glance(&page, &path, 200).await;
        page.goto(&format!("{}{path}", stage.url)).await;
        stage.picture(&page, name).await;
    }
}

#[tokio::test]
async fn home_and_find_fit_every_size_and_break_no_policy() {
    walk(&[("home", "/app"), ("home-table", "/app?table=1"), ("find", "/app/find"), ("find-pro", "/app/find?q=pro")])
        .await;
}

#[tokio::test]
async fn the_pages_of_keys_fit_every_size_and_break_no_policy() {
    walk(&[("keys", "/app/keys"), ("key-stopped", "/app/keys/BATCH"), ("key-month", "/app/keys/PRODUCTION?days=30")])
        .await;
}

#[tokio::test]
async fn the_forms_of_keys_fit_every_size_and_break_no_policy() {
    walk(&[("key-new", "/app/keys/new"), ("key-edit", "/app/keys/BATCH/edit"), ("key-raise", "/app/keys/BATCH/raise")])
        .await;
}

#[tokio::test]
async fn the_questions_about_keys_fit_every_size_and_break_no_policy() {
    walk(&[("key-pause", "/app/keys/PRODUCTION/pause"), ("key-delete", "/app/keys/BATCH/delete")]).await;
}

#[tokio::test]
async fn the_lists_of_requests_fit_every_size_and_break_no_policy() {
    walk(&[("requests", "/app/requests"), ("requests-failed", "/app/requests?state=failed")]).await;
}

#[tokio::test]
async fn long_and_short_periods_fit_every_size_and_break_no_policy() {
    walk(&[
        ("requests-all", "/app/requests?days=all"),
        ("requests-day", "/app/requests?day=2026-12-22&model=gpt-5-mini"),
    ])
    .await;
}

#[tokio::test]
async fn a_request_beside_the_list_fits_every_size_and_breaks_no_policy() {
    walk(&[
        ("requests-open", "/app/requests?state=failed&open=REFUSED"),
        ("requests-none", "/app/requests?key=key_pGKcu3TIzIjwOyqn"),
    ])
    .await;
}

#[tokio::test]
async fn the_page_of_one_request_fits_every_size_and_breaks_no_policy() {
    walk(&[
        ("request", "/app/requests/DONE"),
        ("request-refused", "/app/requests/REFUSED"),
        ("request-running", "/app/requests/req_wRBL3VyVWyQLpk9R"),
    ])
    .await;
}
