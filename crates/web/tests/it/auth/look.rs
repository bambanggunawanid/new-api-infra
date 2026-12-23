//! The pages in a real browser: every size and theme, with and without scripts, and pictures of every state.

use std::time::Duration;

use blance_testkit::{Browser, Look};

use super::programs::{authorize, start};
use super::{link, mail};
use crate::stage::Stage;

#[tokio::test]
async fn pages_before_the_sign_in_fit_every_size() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::open().await;
    stage.customer("rina").await;
    let page = stage.page(&browser, Look::desktop(), None).await;
    for path in ["/signup", "/forgot", "/reset?dead"] {
        stage.walk(&page, path, 200).await;
    }
    for (path, name) in [
        ("/login", "login"),
        ("/signup", "signup"),
        ("/forgot", "forgot"),
        ("/forgot?sent", "forgot-sent"),
        ("/reset?dead", "dead-link"),
    ] {
        page.goto(&format!("{}{path}", stage.url)).await;
        stage.picture(&page, name).await;
    }
    // Mistakes, sent by the browser itself.
    page.goto(&format!("{}/signup", stage.url)).await;
    page.run("document.querySelector('form.form').noValidate = true").await;
    page.fill("#username", "b!").await;
    page.fill("#email", "budi@example").await;
    page.click("label:has(.is-company)").await;
    page.click(".form button.is-wide").await;
    page.wait_for("#terms-error").await;
    assert_eq!(page.run("document.activeElement.id").await, "username", "the first wrong field has the focus");
    assert!(!page.scrolls_sideways().await);
    stage.picture(&page, "signup-errors").await;
    page.goto(&format!("{}/login", stage.url)).await;
    page.fill("#login", "rina").await;
    page.fill("#password", "wrong wrong").await;
    page.click("[data-show]").await;
    assert_eq!(page.attribute("#password", "type").await.as_deref(), Some("text"), "Show shows it");
    page.click(".form button.is-wide").await;
    page.wait_for_text(".auth-says", "The username or password is wrong.").await;
    stage.picture(&page, "login-wrong").await;
}

/// Nothing is written over a pattern: the words of the example stand on its gold, at every size.
#[tokio::test]
async fn the_words_of_the_example_key_stand_on_the_gold() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::open().await;
    let page = stage.page(&browser, Look::desktop(), None).await;
    // Ten tiles are as wide as the drawing; six whole rows of gold lie at its end. Styles may cut it at the right.
    let free = "(() => { const svg = document.querySelector('.is-example svg'), at = svg.getBoundingClientRect(), \
                box = svg.viewBox.baseVal, tile = 40 * Math.max(at.width / box.width, at.height / box.height); \
                return document.querySelector('.auth-left p').getBoundingClientRect().top - (at.bottom - 6 * tile); })()";
    for (width, height) in
        [(320, 640), (390, 844), (640, 900), (768, 1_024), (1_024, 640), (1_360, 860), (1_920, 1_080)]
    {
        page.look(&Look::size(width, height)).await;
        page.goto(&format!("{}/login", stage.url)).await;
        let free = page.run(free).await.as_f64().unwrap();
        assert!(free >= 0.0, "{width} x {height}: {free}");
    }
}

/// E01: the code page looks again by itself until the mail is out, and never while somebody types.
#[tokio::test]
async fn somebody_signs_up_in_a_browser() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::open().await;
    let page = stage.page(&browser, Look::phone(), None).await;
    page.goto(&format!("{}/signup", stage.url)).await;
    assert_eq!(page.run("getComputedStyle(document.querySelector('.owner')).display").await, "none");
    page.fill("#username", "budi").await;
    page.fill("#email", "budi@example.com").await;
    page.fill("#password", "nasi goreng tanpa kecap").await;
    page.click("label:has([value=person])").await;
    page.click("label:has([name=terms])").await;
    page.click(".form button.is-wide").await;
    page.wait_for_url("/signup/verify").await;
    stage.picture(&page, "code-sending").await;
    let code = mail(&stage, "budi@example.com").await.code(6).unwrap();
    page.wait_for_text(".lead", "We sent a 6-digit code.").await;
    stage.walk(&page, "/signup/verify", 200).await;
    page.look(&Look::phone()).await;
    page.goto(&format!("{}/signup/verify", stage.url)).await;
    stage.picture(&page, "code").await;
    page.fill("#code", &code).await;
    page.click(".form button.is-wide").await;
    page.wait_for_url("/app").await;
}

#[tokio::test]
async fn pages_for_a_signed_in_customer_fit_every_size() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::with_sample().await;
    let page = stage.page(&browser, Look::desktop(), Some("rina")).await;
    stage.walk(&page, &authorize("rina-laptop"), 200).await;
    stage.walk(&page, "/device", 200).await;
    page.look(&Look::desktop()).await;
    page.goto(&format!("{}{}", stage.url, authorize("rina-laptop"))).await;
    stage.picture(&page, "authorize").await;
    page.look(&Look::desktop()).await;
    let started = start(&stage, "SG").await;
    stage.db.clock.advance(Duration::from_secs(40));
    page.goto(&format!("{}/device", stage.url)).await;
    stage.picture(&page, "device").await;
    page.fill("#code", &started.user_code).await;
    page.click(".form button.is-wide").await;
    page.wait_for(".allow").await;
    for width in [320, 768, 1_360] {
        page.look(&Look::size(width, 860)).await;
        assert!(!page.scrolls_sideways().await, "{width}");
    }
    stage.picture(&page, "device-check").await;
    page.click("[name=answer][value=deny]").await;
    page.wait_for_url("/device/done").await;
    stage.picture(&page, "device-denied").await;
    stage.db.clock.advance(Duration::from_secs(16 * 60));
    stage.walk(&page, "/confirm?next=/app/account/2fa", 200).await;
    stage.picture(&page, "confirm").await;
}

#[tokio::test]
async fn pages_behind_a_mail_and_the_first_questions_fit_every_size() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::open().await;
    stage.customer("rina").await;
    let mut agent = stage.agent();
    agent.get("/forgot").await;
    agent.send("/forgot", &[("email", "rina@example.com")]).await;
    let link = link(&mail(&stage, "rina@example.com").await, "/reset?t=");
    let page = stage.page(&browser, Look::desktop(), None).await;
    page.goto(&link).await;
    assert_eq!(page.url().await, format!("{}/reset", stage.url));
    stage.walk(&page, "/reset", 200).await;
    stage.picture(&page, "reset").await;
    let old = stage.db.customer_with("lama", |new| {
        (new.email, new.verified, new.restricted_owner) = (None, false, None);
    });
    let old = old.await;
    stage.give_password(old.user).await;
    let page = stage.page(&browser, Look::desktop(), Some("lama")).await;
    stage.walk(&page, "/app/email", 200).await;
    stage.picture(&page, "address").await;
    let half = stage.db.customer_with("half", |new| new.restricted_owner = None).await;
    stage.give_password(half.user).await;
    let page = stage.page(&browser, Look::desktop(), Some("half")).await;
    stage.walk(&page, "/app/email", 200).await;
    stage.picture(&page, "questions").await;
}
