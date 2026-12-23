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
    page.wait_for_text(".lead", "We sent a 6-digit code to b…@example.com.").await;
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

/// Mails in a browser, as a mail program would show them: they fit a phone and load nothing.
#[tokio::test]
async fn mails_fit_a_phone_and_load_nothing() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::open().await;
    let rina = stage.customer("rina").await;
    let budi = stage.customer("budi").await;
    stage.db.sql("UPDATE users SET language = 'id' WHERE username = 'budi'").await;
    for buyer in [&rina, &budi] {
        let (user, id) = (buyer.user, blance_common::Id::random());
        let order = blance_common::OrderId::new(stage.db.store.now());
        stage
            .db
            .write(move |tx| {
                use blance_money::Micros;
                use blance_shapes::{CapPeriod, Notice, Private};
                use blance_store::outbox::{To, push};
                let link = Private(format!("https://shop.example/reset?t={}", "a1B2".repeat(11)));
                let all = [
                    Notice::PasswordReset { link, minutes: 30 },
                    Notice::PaymentCredited {
                        order_id: order,
                        amount_idr: 100_000,
                        balance_idr_micro: Micros::rupiah(202_268),
                    },
                    Notice::NewSignIn { at: tx.now(), place: "Indonesia".into(), browser: "Firefox on Linux".into() },
                    Notice::KeyNearCap {
                        key_id: id,
                        key_name: "layananpelanggantokodaringnusantaraserverutama2026".into(),
                        spent_idr_micro: Micros::rupiah(28_851),
                        cap_idr_micro: Micros::rupiah(32_600),
                        cap_period: CapPeriod::Month,
                    },
                    Notice::SignupCode { code: Private("123456".into()), minutes: 15 },
                ];
                for (n, notice) in all.iter().enumerate() {
                    push(tx, To::Customer(user), notice, &format!("look:{}:{n}", user.0))?;
                }
                Ok(())
            })
            .await;
    }
    stage.settle().await;
    let mails = stage.smtp.mails();
    assert!(mails.len() >= 10);
    let page = browser.page(Look::size(320, 700)).await;
    for (n, mail) in mails.iter().enumerate() {
        let file = stage.db.folder().join(format!("{n}.html"));
        std::fs::write(&file, mail.html()).unwrap();
        page.look(&Look::size(320, 700)).await;
        page.goto(&format!("file://{}", file.display())).await;
        assert!(!page.scrolls_sideways().await, "{}", mail.subject());
        page.assert_clean().await;
        stage.picture(&page, &format!("mail-{n}")).await;
    }
}
