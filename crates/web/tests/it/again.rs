//! The same form twice: a double click, a lost answer, two tabs.

use blance_testkit::{Browser, Look, authenticator_code};

use crate::stage::{Agent, Stage};

async fn budi() -> (Stage, Agent) {
    let stage = Stage::open().await;
    stage.customer("budi").await;
    let agent = stage.agent_of("budi").await;
    (stage, agent)
}

/// The browser shows only the second answer, so the second one has to have the secret too.
#[tokio::test]
async fn a_double_click_shows_the_same_token_twice_and_makes_one() {
    let (stage, mut budi) = budi().await;
    budi.get("/app/account/tokens").await;
    let form = budi.form("/app/account/tokens", &[("name", "nightly")]);
    let (mut a, mut b) = (budi.clone(), budi.clone());
    let (one, two) = tokio::join!(a.post("/app/account/tokens", &form), b.post("/app/account/tokens", &form));
    assert!(one.text("#token").starts_with("blc_pt_"), "{}", one.words());
    assert_eq!(one.body, two.body);
    assert_eq!(stage.db.one::<i64>("SELECT count(*) FROM personal_tokens").await, 1);
    // Somebody else with the same form gets nothing of it.
    stage.customer("tono").await;
    let mut tono = stage.agent_of("tono").await;
    assert_eq!(tono.post("/app/account/tokens", &form).await.status, 403);
    // Ten minutes later it is told that the token exists.
    stage.db.later(std::time::Duration::from_secs(601));
    let got = budi.post("/app/account/tokens", &form).await;
    assert!(budi.follow(got).await.text(".flash").starts_with("That token was made already."));
}

/// Turning the second factor on gives the session a new cookie. The second click left with the old one.
#[tokio::test]
async fn a_double_click_shows_the_same_recovery_codes_twice_and_signs_nobody_out() {
    let (stage, mut budi) = budi().await;
    budi.get("/app/account/2fa").await;
    let got = budi.send("/app/account/2fa/start", &[]).await;
    let page = budi.follow(got).await;
    let code = authenticator_code(&page.text("#secret"), stage.db.store.now());
    let form = budi.form("/app/account/2fa/finish", &[("code", &code)]);
    let mut old = budi.clone();
    let first = budi.post("/app/account/2fa/finish", &form).await;
    assert_eq!(first.count(".recovery li"), 10, "{}", first.words());
    for agent in [&mut old, &mut budi.clone()] {
        let again = agent.post("/app/account/2fa/finish", &form).await;
        assert_eq!((again.status, &again.body), (200, &first.body), "with the old cookie and with the new one");
        assert_eq!(agent.get("/app/account").await.status, 200, "and with the new cookie it goes on");
    }
    // A stolen old cookie opens nothing else, and neither does the form without its cookie.
    let mut thief = stage.agent();
    assert_eq!(thief.post("/app/account/2fa/finish", &form).await.status, 303);
    // Ten new codes, also once.
    budi.get("/app/account/2fa").await;
    let form = budi.form("/app/account/2fa/codes", &[]);
    let first = budi.post("/app/account/2fa/codes", &form).await;
    assert_eq!(budi.post("/app/account/2fa/codes", &form).await.body, first.body);
}

#[tokio::test]
async fn a_double_click_on_closing_still_says_that_the_account_is_closed() {
    let (_stage, mut budi) = budi().await;
    budi.get("/app/account/close").await;
    let form = budi.form("/app/account/close", &[]);
    let mut again = budi.clone();
    let first = budi.post("/app/account/close", &form).await;
    assert_eq!(first.text("h1"), "Your account is closed");
    assert_eq!(again.post("/app/account/close", &form).await.body, first.body);
}

/// The link for Telegram exists once too: a second click must not end it for a new one.
#[tokio::test]
async fn a_double_click_makes_one_link_for_telegram() {
    let (stage, mut budi) = budi().await;
    stage.accounts.remember_bot("example_bot".to_owned()).await.unwrap();
    budi.get("/app/account/telegram").await;
    let form = budi.form("/app/account/telegram", &[("cap", "25000")]);
    let first = budi.post("/app/account/telegram", &form).await;
    let second = budi.post("/app/account/telegram", &form).await;
    assert_eq!(first.attr(".steps a", "href"), second.attr(".steps a", "href"));
    assert_eq!(stage.db.one::<i64>("SELECT count(*) FROM telegram_links").await, 1);
}

/// The same in a browser, where a second click gives up the first request.
#[tokio::test]
async fn a_double_click_in_a_browser_does_not_lose_the_only_copy_of_a_secret() {
    let Some(browser) = Browser::start().await else { return };
    // Without the script nothing holds the second click back. With it the form is sent once.
    for wait in [0, 15, 80] {
        let (stage, _) = budi().await;
        let page = stage.page(&browser, Look::desktop(), Some("budi")).await;
        // `submit()` passes the listener of the script, as a page without it would.
        let twice = |form: &str| {
            format!(
                "(() => {{ const f = document.querySelector('form[action=\"{form}\"]'); f.submit(); \
                 setTimeout(() => f.submit(), {wait}); }})()"
            )
        };
        page.goto(&format!("{}/app/account/tokens", stage.url)).await;
        page.fill("#name", "nightly").await;
        page.run(&twice("/app/account/tokens")).await;
        page.wait_for("#token").await;
        assert_eq!(stage.db.one::<i64>("SELECT count(*) FROM personal_tokens").await, 1, "{wait} ms");
        page.goto(&format!("{}/app/account/2fa", stage.url)).await;
        page.click(".halves-form .button").await;
        page.wait_for("svg.qr").await;
        let secret = page.text("#secret").await;
        page.fill("#code", &authenticator_code(&secret, stage.db.store.now())).await;
        page.run(&twice("/app/account/2fa/finish")).await;
        // The answer to the second click has to stay, not only the first one for a moment.
        let mut seen = 0;
        while seen < 5 {
            page.wait_for(".recovery li:nth-child(10)").await;
            tokio::time::sleep(std::time::Duration::from_millis(60)).await;
            seen = if page.count(".recovery li").await == 10 { seen + 1 } else { 0 };
        }
        assert_eq!(stage.db.one::<i64>("SELECT count(*) FROM recovery_codes").await, 10, "{wait} ms");
        page.goto(&format!("{}/app/account/2fa", stage.url)).await;
        assert!(page.text("h1").await.contains("is on."), "{wait} ms: still signed in");
    }
}

/// With the script the second click is not sent at all.
#[tokio::test]
async fn the_script_sends_a_form_once() {
    let Some(browser) = Browser::start().await else { return };
    let (stage, _) = budi().await;
    let page = stage.page(&browser, Look::desktop(), Some("budi")).await;
    page.goto(&format!("{}/app/account/tokens", stage.url)).await;
    let sent = "(() => { let sent = 0; document.addEventListener('submit', e => { if (!e.defaultPrevented) sent++; \
                e.preventDefault(); }); const b = document.querySelector('form[action=\"/app/account/tokens\"] p .button'); \
                document.getElementById('name').value = 'nightly'; b.click(); b.click(); b.click(); return sent; })()";
    assert_eq!(page.run(sent).await, 1);
}
