//! The pages of the account in a real browser: every size, with and without scripts, light and dark.

use blance_shapes::LinkClaim;
use blance_testkit::{Browser, Look, authenticator_code};

use crate::account::open;
use crate::auth::programs::{signed_in, start};
use crate::stage::Stage;

#[tokio::test]
async fn the_page_telegram_changes_when_somebody_presses_connect() {
    let Some(browser) = Browser::start().await else { return };
    let (stage, _) = open().await;
    stage.accounts.remember_bot("example_bot".to_owned()).await.unwrap();
    let page = stage.page(&browser, Look::desktop(), Some("rina")).await;
    page.goto(&format!("{}/app/account/telegram", stage.url)).await;
    stage.picture(&page, "telegram").await;
    page.look(&Look::desktop()).await;
    page.click(".account-task form .button").await;
    page.wait_for("svg.qr").await;
    stage.picture(&page, "telegram-offer").await;
    let code = page.attribute(".steps a", "href").await.unwrap().rsplit('=').next().unwrap().to_owned();
    let (name, username) = ("Rina".to_owned(), Some("rina_k".to_owned()));
    let claim = LinkClaim { code, telegram_user_id: 77, name, username, language: "en".to_owned() };
    stage.accounts.claim_telegram(claim).await.unwrap();
    page.wait_for_text("h1", "“Rina” wants to connect.").await;
    page.assert_clean().await;
    stage.picture(&page, "telegram-claimed").await;
}

/// The three questions of the account, in the window: whole words, the tile of the key they are about, and the button.
#[tokio::test]
async fn questions_have_room_for_their_words_and_show_the_key_they_are_about() {
    let Some(browser) = Browser::start().await else { return };
    let stage = furnished().await;
    stage.accounts.remember_bot("example_bot".to_owned()).await.unwrap();
    let mut agent = stage.agent_of("rina").await;
    agent.get("/app/account/telegram").await;
    let code = agent.send("/app/account/telegram", &[("cap", "25000")]).await.attr(".steps a", "href").unwrap();
    let code = code.rsplit('=').next().unwrap().to_owned();
    let claim = LinkClaim { code, telegram_user_id: 77, name: "Rina".into(), username: None, language: "en".into() };
    stage.accounts.claim_telegram(claim).await.unwrap();
    let page = agent.get("/app/account/telegram").await;
    agent.send(&page.attr("form[action$='/allow']", "action").unwrap(), &[]).await;
    let page = stage.page(&browser, Look::phone(), Some("rina")).await;
    for (name, tiles) in [("tokens", 0), ("devices", 1), ("telegram", 1)] {
        for (look, least) in [(Look::phone(), 240.0), (Look::desktop(), 500.0)] {
            page.look(&look).await;
            page.goto(&format!("{}/app/account/{name}", stage.url)).await;
            page.click(".program-acts a").await;
            page.wait_for("dialog h1").await;
            let width = page.run("document.querySelector('dialog h1').getBoundingClientRect().width").await;
            assert!(width.as_f64().unwrap() >= least, "{name} at {} px: {width}", look.width);
            assert_eq!(page.count("dialog .question > .tile-icon").await, tiles, "{name}");
            page.assert_clean().await;
        }
        stage.picture(&page, &format!("question-{name}")).await;
    }
}

/// The account of the designs with two programs, a sign-in that waits, and a token.
async fn furnished() -> Stage {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    signed_in(&stage, &mut agent, "rina-laptop").await;
    signed_in(&stage, &mut agent, "customer-support-assistant-production-jakarta-west").await;
    start(&stage, "ID").await;
    agent.get("/app/account/tokens").await;
    agent.send("/app/account/tokens", &[("name", "monthly report")]).await;
    stage
}

/// Every size of 50-web.md 0.11, and the pictures.
async fn fits(names: &[&str]) {
    let Some(browser) = Browser::start().await else { return };
    let stage = furnished().await;
    let page = stage.page(&browser, Look::desktop(), Some("rina")).await;
    for name in names {
        let path = format!("/app/account/{name}");
        let path = path.trim_end_matches('/');
        stage.walk(&page, path, 200).await;
        page.goto(&format!("{}{path}", stage.url)).await;
        stage.picture(&page, &format!("account-{}", if name.is_empty() { "home" } else { name })).await;
    }
}

#[tokio::test]
async fn the_account_and_its_lists_fit_every_size() {
    fits(&["", "sessions"]).await;
}

#[tokio::test]
async fn programs_and_tokens_fit_every_size() {
    fits(&["devices", "tokens"]).await;
}

#[tokio::test]
async fn forms_of_the_account_fit_every_size() {
    fits(&["email", "password"]).await;
}

#[tokio::test]
async fn notices_and_the_second_factor_fit_every_size() {
    fits(&["notices", "2fa"]).await;
}

#[tokio::test]
async fn export_and_closing_fit_every_size() {
    fits(&["export", "close"]).await;
}

#[tokio::test]
async fn setting_up_the_second_factor_fits_every_size() {
    let Some(browser) = Browser::start().await else { return };
    let (stage, mut agent) = open().await;
    let page = stage.page(&browser, Look::desktop(), Some("rina")).await;
    page.goto(&format!("{}/app/account/2fa", stage.url)).await;
    page.click(".account-task .button").await;
    page.wait_for("svg.qr").await;
    stage.walk(&page, "/app/account/2fa", 200).await;
    page.goto(&format!("{}/app/account/2fa", stage.url)).await;
    stage.picture(&page, "account-2fa-setup").await;
    page.look(&Look::desktop()).await;
    let secret = page.text("#secret").await;
    page.fill("#code", &authenticator_code(&secret, stage.db.store.now())).await;
    page.click(".account-steps .button").await;
    page.wait_for(".recovery").await;
    page.assert_clean().await;
    stage.picture(&page, "account-2fa-codes").await;
    page.goto(&format!("{}/app/account", stage.url)).await;
    page.wait_for_text(".guards", "10 recovery codes are left.").await;
    assert_eq!(agent.get("/app/account").await.status, 303, "other browsers are signed out");
}
