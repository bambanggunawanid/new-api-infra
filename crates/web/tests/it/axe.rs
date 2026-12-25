//! axe-core on every page of this area. The script is not in this repository: `BLANCE_AXE` names the file, and without it
//! these tests do nothing.

use blance_testkit::{Browser, Look, Page, authenticator_code};

use crate::stage::Stage;

/// Runs the rules on the open page and collects what they find.
async fn axe(page: &Page, name: &str, all: &mut Vec<String>) {
    let script = std::fs::read_to_string(std::env::var("BLANCE_AXE").unwrap()).unwrap();
    page.run(&format!("{script}; 0")).await;
    let ask = "axe.run(document, { resultTypes: ['violations'], runOnly: ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa', \
               'best-practice'] }).then(r => r.violations.map(v => v.id + ' (' + v.impact + '): ' + v.nodes.slice(0, 3).map(n => \
               n.target.join(' ')).join(', ')))";
    let found = page.run(ask).await;
    all.extend(found.as_array().into_iter().flatten().map(|one| format!("{name}: {}", one.as_str().unwrap())));
    page.take_problems().await;
}

#[tokio::test]
async fn axe_finds_nothing_on_money_and_build() {
    if std::env::var_os("BLANCE_AXE").is_none() {
        return;
    }
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::with_sample().await;
    let page = stage.page(&browser, Look::desktop(), Some("rina")).await;
    let mut all = Vec::new();
    let mut agent = stage.agent_of("rina").await;
    agent.get("/app/money").await;
    let qris = agent.send("/app/money", &[("amount", "50000"), ("method", "QRIS")]).await.leads_to().to_owned();
    agent.get("/app/money").await;
    let bank = agent.send("/app/money", &[("amount", "50000"), ("method", "BNIVA")]).await.leads_to().to_owned();
    let paid: String = stage.db.one("SELECT id FROM orders WHERE state = 'credited' LIMIT 1").await;
    let paths = ["/app/money", "/app/build", "/app/build/try", "/app/build/prices?tokens_in=x"].map(str::to_owned);
    let more = [qris, bank, format!("/app/money/{paid}")];
    let paths: Vec<String> = paths.into_iter().chain(more).collect();
    for round in 0..2 {
        for look in [Look::desktop(), Look::phone().dark()] {
            let part = if round == 0 { paths.len() } else { 1 };
            for path in &paths[..part] {
                // A tab of its own, closed afterwards: see the test of the live streams.
                let tab = page.another(look.clone()).await;
                tab.goto(&format!("{}{path}", stage.url)).await;
                axe(&tab, &format!("{round} {path} dark {} {}", look.dark, look.width), &mut all).await;
                tab.close().await;
            }
        }
        stage.db.sql("UPDATE orders SET state = 'cancelled' WHERE state = 'pending'").await;
    }
    assert!(all.is_empty(), "{all:#?}");
}

#[tokio::test]
async fn axe_finds_nothing_on_the_account() {
    if std::env::var_os("BLANCE_AXE").is_none() {
        return;
    }
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::with_sample().await;
    stage.accounts.remember_bot("example_bot".to_owned()).await.unwrap();
    let page = stage.page(&browser, Look::desktop(), Some("rina")).await;
    let mut all = Vec::new();
    for (n, name) in [
        "",
        "/email",
        "/password",
        "/2fa",
        "/sessions",
        "/devices",
        "/tokens",
        "/telegram",
        "/notices",
        "/export",
        "/close",
    ]
    .into_iter()
    .enumerate()
    {
        let look = if n % 2 == 0 { Look::desktop() } else { Look::phone().dark() };
        page.look(&look).await;
        page.goto(&format!("{}/app/account{name}", stage.url)).await;
        axe(&page, &format!("account{name}"), &mut all).await;
    }
    page.look(&Look::desktop()).await;
    page.goto(&format!("{}/app/account/telegram", stage.url)).await;
    page.click(".account-task form .button").await;
    page.wait_for("svg.qr").await;
    axe(&page, "telegram offer", &mut all).await;
    let code = page.attribute(".steps a", "href").await.unwrap().rsplit('=').next().unwrap().to_owned();
    let claim = blance_shapes::LinkClaim {
        code,
        telegram_user_id: 77,
        name: "Rina".into(),
        username: None,
        language: "en".to_owned(),
    };
    stage.accounts.claim_telegram(claim).await.unwrap();
    page.wait_for_text("h1", "wants to connect.").await;
    axe(&page, "telegram claimed", &mut all).await;
    page.goto(&format!("{}/app/account/2fa", stage.url)).await;
    page.click(".account-task .button").await;
    page.wait_for("svg.qr").await;
    axe(&page, "2fa setup", &mut all).await;
    let secret = page.text("#secret").await;
    page.fill("#code", &authenticator_code(&secret, stage.db.store.now())).await;
    page.click(".account-steps .button").await;
    page.wait_for(".recovery").await;
    axe(&page, "2fa codes", &mut all).await;
    page.goto(&format!("{}/app/account/2fa", stage.url)).await;
    axe(&page, "2fa on", &mut all).await;
    assert!(all.is_empty(), "{all:#?}");
}
