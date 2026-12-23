//! Every state of the pages before the console, in a real browser: none scrolls sideways, and with `BLANCE_LOOK` there is a
//! picture of each.

use std::time::Duration;

use blance_common::{Country, Network};
use blance_testkit::{Browser, Look, Page, SmtpStage, SmtpTrouble, authenticator_code};
use serde_json::json;

use crate::stage::{PASSWORD, Plan, Stage};

async fn shot(stage: &Stage, page: &Page, name: &str) {
    for width in [320, 768] {
        page.look(&Look::size(width, 860)).await;
        assert!(!page.scrolls_sideways().await, "{name} at {width} px");
    }
    stage.picture(page, name).await;
    page.look(&Look::desktop()).await;
}

const GO: &str = ".form button.is-wide";

async fn login(page: &Page, stage: &Stage, name: &str, password: &str) {
    page.goto(&format!("{}/login", stage.url)).await;
    page.fill("#login", name).await;
    page.fill("#password", password).await;
    page.click(GO).await;
}

/// A step that reloads the same address: wait until the old document is gone.
async fn press(page: &Page, selector: &str) {
    page.run("document.documentElement.dataset.old = '1'").await;
    page.run("document.querySelectorAll('form').forEach(f => f.noValidate = true)").await;
    page.click(selector).await;
    page.wait_for("html:not([data-old]) main").await;
}

#[tokio::test]
async fn signing_in_fits_every_size_in_every_state() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::open().await;
    stage.customer("rina").await;
    stage.customer("hold").await;
    stage.db.sql("UPDATE users SET state = 'frozen', on_hold = 'x' WHERE username = 'hold'").await;
    let page = stage.page(&browser, Look::desktop(), None).await;
    for (path, name) in [
        ("/login", "login"),
        ("/login?ended=1", "login-ended"),
        ("/login?ended=twice", "login-twice"),
        ("/login?ended=out", "login-out"),
    ] {
        page.goto(&format!("{}{path}", stage.url)).await;
        shot(&stage, &page, name).await;
    }
    page.goto(&format!("{}/login", stage.url)).await;
    press(&page, GO).await;
    shot(&stage, &page, "login-empty-sent").await;
    login(&page, &stage, "hold", PASSWORD).await;
    page.wait_for_text("h1", "on hold").await;
    shot(&stage, &page, "login-hold").await;
    // Strangers have tried so often that this browser, which nobody knows here, has to wait as well.
    let mut stranger = stage.agent();
    stranger.get("/login").await;
    while stranger.send("/login", &[("login", "rina"), ("password", "wrong")]).await.status != 429 {}
    login(&page, &stage, "rina", "wrong wrong").await;
    page.wait_for_text(".auth-says", "Too many").await;
    shot(&stage, &page, "login-wait").await;
}

#[tokio::test]
async fn pages_without_scripts_or_mail_fit_every_size() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::open().await;
    let page = browser.page(Look::desktop().without_script()).await;
    page.goto(&format!("{}/login", stage.url)).await;
    shot(&stage, &page, "login-noscript").await;
    let off = Plan { mail: false, ..Plan::default() }.open().await;
    let page = browser.page(Look::desktop()).await;
    page.goto(&format!("{}/login", off.url)).await;
    shot(&stage, &page, "login-mail-off").await;
    page.goto(&format!("{}/signup", off.url)).await;
    shot(&stage, &page, "signup-mail-off").await;
    page.goto(&format!("{}/forgot", off.url)).await;
    shot(&stage, &page, "forgot-mail-off").await;
}

#[tokio::test]
async fn the_second_factor_fits_every_size_in_every_state() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::open().await;
    let rina = stage.customer("rina").await;
    let agent = stage.agent_of("rina").await;
    let visit = stage.accounts.visit(&agent.cookie_header(), &Network::local()).await.unwrap().unwrap();
    let setup = stage.accounts.start_codes(&visit).await.unwrap();
    let secret = setup.secret.expose().clone();
    let codes = stage.accounts.finish_codes(&visit, &authenticator_code(&secret, stage.db.store.now())).await.unwrap();
    let page = stage.page(&browser, Look::desktop(), None).await;
    login(&page, &stage, "rina", PASSWORD).await;
    page.wait_for_url("/login/code").await;
    page.wait_for("#code").await;
    shot(&stage, &page, "factor").await;
    page.fill("#code", "000000").await;
    press(&page, GO).await;
    shot(&stage, &page, "factor-wrong").await;
    page.goto(&format!("{}/login/code?with=recovery", stage.url)).await;
    shot(&stage, &page, "factor-recovery").await;
    page.goto(&format!("{}/login/code", stage.url)).await;
    for _ in 0..25 {
        page.fill("#code", "000000").await;
        press(&page, GO).await;
        if page.count("#code-error").await == 0 || !page.text("#code-error").await.contains("not right") {
            break;
        }
    }
    shot(&stage, &page, "factor-many").await;
    // confirm with a code
    stage.db.clock.advance(Duration::from_secs(3600));
    login(&page, &stage, "rina", PASSWORD).await;
    page.wait_for_url("/login/code").await;
    page.wait_for("#code").await;
    page.fill("#code", codes.value.0[0].expose()).await;
    press(&page, GO).await;
    stage.db.clock.advance(Duration::from_secs(3600));
    page.goto(&format!("{}/confirm?next=/app/account/2fa", stage.url)).await;
    shot(&stage, &page, "confirm-code").await;
    // removal link
    let by = blance_accounts::operators::By::host("ayu");
    stage.accounts.start_totp_removal(by, rina.id, "asked by phone".to_owned()).await.unwrap();
    stage.settle().await;
    let link = stage.smtp.mails().iter().flat_map(|m| m.links()).find(|l| l.contains("keep-codes")).unwrap();
    let page = browser.page(Look::desktop()).await;
    page.goto(&link).await;
    shot(&stage, &page, "keep-codes").await;
    press(&page, GO).await;
    shot(&stage, &page, "keep-codes-after").await;
}

async fn fill_sign_up(page: &Page, stage: &Stage, name: &str, email: &str) {
    page.goto(&format!("{}/signup", stage.url)).await;
    page.fill("#username", name).await;
    page.fill("#email", email).await;
    page.fill("#password", "nasi goreng tanpa kecap").await;
    page.click("label:has([value=person])").await;
    page.click("label:has([name=terms])").await;
}

#[tokio::test]
async fn signing_up_fits_every_size_in_every_state() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::open().await;
    let page = stage.page(&browser, Look::desktop(), None).await;
    page.goto(&format!("{}/signup", stage.url)).await;
    shot(&stage, &page, "signup").await;
    press(&page, GO).await;
    shot(&stage, &page, "signup-empty-sent").await;
    page.goto(&format!("{}/signup", stage.url)).await;
    page.click("label:has([value=company])").await;
    shot(&stage, &page, "signup-company").await;
    fill_sign_up(
        &page,
        &stage,
        "namapelangganpanjang",
        "alamat.surat.pelanggan.yang.panjang.sekali@nusantara-contoh.example.com",
    )
    .await;
    press(&page, GO).await;
    page.wait_for("#code").await;
    stage.settle().await;
    page.wait_for_text(".lead", "We sent").await;
    shot(&stage, &page, "verify-sent").await;
    page.fill("#code", "000000").await;
    press(&page, GO).await;
    shot(&stage, &page, "verify-wrong").await;
    page.goto(&format!("{}/signup/verify", stage.url)).await;
    stage.settle().await;
    shot(&stage, &page, "verify-too-soon").await;
    page.goto(&format!("{}/signup/verify", stage.url)).await;
    stage.db.clock.advance(Duration::from_secs(16 * 60));
    page.reload().await;
    shot(&stage, &page, "verify-expired").await;
    press(&page, GO).await;
    shot(&stage, &page, "verify-resent").await;
    stage.db.clock.advance(Duration::from_secs(2 * 86_400));
    page.goto(&format!("{}/signup/verify", stage.url)).await;
    shot(&stage, &page, "signup-over").await;
    // refused and waiting
    let stage = Stage::open().await;
    stage.smtp.always(SmtpStage::Recipient, SmtpTrouble::Refuse(550, "no".to_owned()));
    let page = stage.page(&browser, Look::desktop(), None).await;
    fill_sign_up(&page, &stage, "budi", "budi@example.com").await;
    press(&page, GO).await;
    page.wait_for("#code").await;
    stage.settle().await;
    page.goto(&format!("{}/signup/verify", stage.url)).await;
    shot(&stage, &page, "verify-refused").await;
    let stage = Stage::open().await;
    stage.smtp.always(SmtpStage::Recipient, SmtpTrouble::Refuse(450, "later".to_owned()));
    let page = stage.page(&browser, Look::desktop(), None).await;
    fill_sign_up(&page, &stage, "budi", "budi@example.com").await;
    press(&page, GO).await;
    page.wait_for("#code").await;
    stage.settle().await;
    page.goto(&format!("{}/signup/verify", stage.url)).await;
    shot(&stage, &page, "verify-waiting").await;
    // taken in the meantime
    let stage = Stage::open().await;
    let page = stage.page(&browser, Look::desktop(), None).await;
    fill_sign_up(&page, &stage, "budi", "budi@example.com").await;
    press(&page, GO).await;
    page.wait_for("#code").await;
    stage.settle().await;
    let code = stage.smtp.mails()[0].code(6).unwrap();
    stage.db.customer_with("budi", |new| new.email = None).await;
    page.goto(&format!("{}/signup/verify", stage.url)).await;
    page.fill("#code", &code).await;
    press(&page, GO).await;
    shot(&stage, &page, "verify-taken").await;
    // closed, and too many
    stage.set("signup.open", json!(false)).await;
    page.goto(&format!("{}/signup", stage.url)).await;
    shot(&stage, &page, "signup-closed").await;
    page.goto(&format!("{}/login", stage.url)).await;
    shot(&stage, &page, "login-closed").await;
    let bots = Plan { turnstile: true, ..Plan::default() }.open().await;
    let page = browser.page(Look::desktop().without_script()).await;
    page.goto(&format!("{}/signup", bots.url)).await;
    shot(&stage, &page, "signup-bot-noscript").await;
    page.goto(&format!("{}/forgot", bots.url)).await;
    shot(&stage, &page, "forgot-bot-noscript").await;
}

#[tokio::test]
async fn passwords_and_first_questions_fit_every_size_in_every_state() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::open().await;
    stage.customer("rina").await;
    let page = stage.page(&browser, Look::desktop(), None).await;
    page.goto(&format!("{}/forgot", stage.url)).await;
    shot(&stage, &page, "forgot").await;
    page.fill("#email", "rina").await;
    press(&page, GO).await;
    shot(&stage, &page, "forgot-wrong").await;
    page.fill("#email", "rina@example.com").await;
    press(&page, GO).await;
    shot(&stage, &page, "forgot-sent").await;
    page.goto(&format!("{}/reset?dead", stage.url)).await;
    shot(&stage, &page, "dead").await;
    stage.settle().await;
    let link = stage.smtp.mails()[0].links().into_iter().find(|l| l.contains("/reset?t=")).unwrap();
    page.goto(&link).await;
    shot(&stage, &page, "reset").await;
    page.fill("#password", "short").await;
    press(&page, GO).await;
    shot(&stage, &page, "reset-short").await;
    page.fill("#password", "bakso kuah tanpa micin").await;
    press(&page, GO).await;
    shot(&stage, &page, "reset-saved").await;
    // address undo
    stage.customer("ibu").await;
    let agent = stage.agent_of("ibu").await;
    let visit = stage.accounts.visit(&agent.cookie_header(), &Network::local()).await.unwrap().unwrap();
    stage.accounts.change_email(&visit, "thief@example.org").await.unwrap();
    stage.settle().await;
    let code = stage.smtp.mails_to("thief@example.org").pop().unwrap().code(6).unwrap();
    stage.accounts.confirm_email(&visit, &code).await.unwrap();
    stage.settle().await;
    let link = stage.smtp.mails().iter().flat_map(|m| m.links()).find(|l| l.contains("/email/undo?t=")).unwrap();
    page.goto(&link).await;
    shot(&stage, &page, "undo").await;
    press(&page, GO).await;
    shot(&stage, &page, "undo-reset").await;
    // imported
    let old = stage
        .db
        .customer_with("lama", |new| {
            (new.email, new.verified, new.country, new.restricted_owner) = (None, false, None, None);
        })
        .await;
    stage.give_password(old.user).await;
    let page = stage.page(&browser, Look::desktop(), Some("lama")).await;
    page.goto(&format!("{}/app/email", stage.url)).await;
    shot(&stage, &page, "address").await;
    stage.db.clock.advance(Duration::from_secs(3600));
    page.goto(&format!("{}/app/email", stage.url)).await;
    shot(&stage, &page, "address-proof").await;
    page.fill("#email", "alamat.surat.pelanggan.yang.panjang.sekali@nusantara-contoh.example.com").await;
    page.fill("[name=_proof]", PASSWORD).await;
    press(&page, GO).await;
    page.wait_for("#code").await;
    stage.settle().await;
    stage.db.clock.advance(Duration::from_secs(16 * 60 - 120));
    page.goto(&format!("{}/app/email", stage.url)).await;
    shot(&stage, &page, "address-code").await;
    page.fill("#code", "111111").await;
    if page.count("[name=_proof]").await > 0 {
        page.fill("[name=_proof]", PASSWORD).await;
    }
    press(&page, GO).await;
    shot(&stage, &page, "address-code-wrong").await;
    let half = stage.db.customer_with("half", |new| new.restricted_owner = None).await;
    stage.give_password(half.user).await;
    let page = stage.page(&browser, Look::desktop(), Some("half")).await;
    page.goto(&format!("{}/app/email", stage.url)).await;
    shot(&stage, &page, "questions").await;
    page.click("label:has([value=company])").await;
    press(&page, GO).await;
    shot(&stage, &page, "questions-wrong").await;
    stage.customer("lain").await;
    let page = stage.page(&browser, Look::desktop(), Some("lain")).await;
    stage.db.clock.advance(Duration::from_secs(3600));
    page.goto(&format!("{}/confirm?next=/app/account/2fa", stage.url)).await;
    shot(&stage, &page, "confirm").await;
}

const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
fn authorize(name: &str, client: &str) -> String {
    format!(
        "/authorize?client_id={client}&redirect_uri=http%3A%2F%2F127.0.0.1%3A49152%2Fcallback&code_challenge={CHALLENGE}&code_challenge_method=S256&state=abc&scope=account%3Aread+keys%3Aread+keys%3Awrite&device_name={name}"
    )
}

#[tokio::test]
async fn programs_fit_every_size_in_every_state() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::with_sample().await;
    let page = stage.page(&browser, Look::desktop(), Some("rina")).await;
    page.goto(&format!("{}{}", stage.url, authorize("rina-laptop", "blance-cli"))).await;
    shot(&stage, &page, "authorize").await;
    page.run("document.querySelector('[name=cap][value=own]').click()").await;
    press(&page, "[value=allow]").await;
    shot(&stage, &page, "authorize-own-empty").await;
    page.fill("#own", "999.999.999").await;
    shot(&stage, &page, "authorize-own-nine").await;
    stage.db.clock.advance(Duration::from_secs(3600));
    page.goto(&format!(
        "{}{}",
        stage.url,
        authorize("komputer-kantor-pusat-toko-daring-nusantara-lantai-dua-2026", "blance-desktop")
    ))
    .await;
    shot(&stage, &page, "authorize-old").await;
    page.fill("[name=_proof]", "wrong").await;
    press(&page, "[value=allow]").await;
    shot(&stage, &page, "authorize-old-wrong").await;
    page.goto(&format!("{}{}", stage.url, authorize("a", "blance-cli").replace("127.0.0.1", "evil.example"))).await;
    shot(&stage, &page, "authorize-stranger").await;
    // device
    page.goto(&format!("{}/device", stage.url)).await;
    shot(&stage, &page, "device").await;
    page.fill("#code", "BCDF-GHJK").await;
    press(&page, GO).await;
    shot(&stage, &page, "device-wrong").await;
    let network = Network { country: Country::parse("SG"), ..Network::local() };
    let started = stage
        .accounts
        .start_code_sign_in("blance-cli", "account:read keys:read keys:write", "build-server-01", &network)
        .await
        .unwrap();
    stage.db.clock.advance(Duration::from_secs(100));
    page.goto(&format!("{}/device", stage.url)).await;
    page.fill("#code", &started.user_code).await;
    press(&page, GO).await;
    shot(&stage, &page, "check").await;
    page.run("document.querySelector('[name=cap][value=own]').click()").await;
    press(&page, "[value=allow]").await;
    shot(&stage, &page, "check-wrong").await;
    press(&page, "[value=deny]").await;
    shot(&stage, &page, "device-denied").await;
    page.goto(&format!("{}/device/done", stage.url)).await;
    shot(&stage, &page, "device-done").await;
}
