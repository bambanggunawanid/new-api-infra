//! E02: everything that a customer does, in a browser that runs no script.

use std::time::Duration;

use blance_e2e::{Door, PASSWORD, Stack};
use blance_money::Micros;
use blance_testkit::{Answer, Look, eventually};
use http::Method;
use serde_json::json;

use crate::browser;

#[tokio::test]
async fn e02_a_customer_does_everything_in_a_browser_without_scripts() {
    let stack = Stack::start().await;
    let rina = stack.customer_with_credit("rina", 0).await;
    let page = stack.window(&browser().await, Look::phone().without_script(), &rina).await;
    let open = async |path: &str| assert_eq!(page.goto(&format!("{}{path}", stack.site)).await, 200, "{path}");
    let balance = async || stack.db.one::<Micros>("SELECT balance FROM wallets").await;

    // Pay by QRIS. The page tells after a reload, because nothing tells it to look again.
    open("/app/money").await;
    page.click("label:has([name=amount][value='100000'])").await;
    page.click("label:has([name=method][value=QRIS])").await;
    page.click("form[action='/app/money'] button:not([type=button])").await;
    page.wait_for_url("/app/money/TU-").await;
    page.wait_for(".pay-picture svg").await;
    let order = page.url().await.rsplit('/').next().unwrap().to_owned();
    stack.outside.tripay.pay(&order);
    assert_eq!(stack.outside.tripay.callback(&order).send().await.status, 200);
    page.reload().await;
    page.wait_for("#payment[data-state=credited]").await;

    // A code for Rp 25.000 more.
    let code = stack.top_up_code(25_000).await;
    open("/app/money").await;
    if page.count("details:not([open]) [name=code]").await > 0 {
        page.click("details:has([name=code]) summary").await;
    }
    page.fill("form[action='/app/money/redeem'] [name=code]", &code).await;
    page.click("form[action='/app/money/redeem'] button").await;
    eventually(Duration::from_secs(10), || async { balance().await == Micros::rupiah(125_000) }).await;

    // A key, and a request with it.
    open("/app/keys/new").await;
    page.fill("#name", "my-app").await;
    page.click("label:has([name=cap][value='25000'])").await;
    page.click(".new-key button.button").await;
    let secret = page.text("#secret-text").await;
    let key = page.url().await.split(['?', '#']).next().unwrap().trim_start_matches(&stack.site).to_owned();
    let ask = async || {
        let body = json!({"model": "small-1", "max_tokens": 100, "messages": [{"role": "user", "content": "Halo"}]});
        Door::ask(Method::POST, &format!("{}/v1/messages", stack.api), &secret, Some(&body)).await.status
    };
    stack.outside.model.next(Answer::text("Halo dunia"));
    assert_eq!(ask().await, 200);
    let id = stack.db.one::<String>("SELECT public_id FROM requests").await;
    open("/app").await;
    page.click(&format!("a[href='/app/requests/{id}']")).await;
    page.wait_for_url(&id).await;

    // Raise the cap, pause, resume.
    open(&format!("{key}/raise")).await;
    page.click("label:has([name=cap][value=own])").await;
    page.fill("[name=own]", "60000").await;
    page.click(&format!("form[action='{key}/raise'] button.button")).await;
    let cap = async || stack.db.one::<Micros>("SELECT cap FROM api_keys WHERE kind = 'normal'").await;
    eventually(Duration::from_secs(10), || async { cap().await == Micros::rupiah(60_000) }).await;
    open(&key).await;
    page.click(&format!("form[action='{key}/pause'] button")).await;
    page.wait_for(&format!("form[action='{key}/resume']")).await;
    assert_eq!(ask().await, 403);
    page.click(&format!("form[action='{key}/resume'] button")).await;
    page.wait_for(&format!("form[action='{key}/pause']")).await;

    // Later the key is shown again only for the password.
    stack.advance(Duration::from_secs(16 * 60)).await;
    open(&key).await;
    assert_eq!(page.count("#secret-text").await, 0);
    page.click(&format!("form[action='{key}/reveal'] button")).await;
    page.fill("[name=_proof]", PASSWORD).await;
    page.click(".question button.button").await;
    assert_eq!(page.text("#secret-text").await, secret);

    open("/app/account").await;
    page.click("form[action='/logout'] button").await;
    page.wait_for_url("/login").await;
    page.goto(&format!("{}/app", stack.site)).await;
    assert!(page.url().await.contains("/login"));
    page.take_problems().await;
    stack.db.is_sound().await;
}
