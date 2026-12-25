//! The whole console in a real browser: every address on every width, the keyboard alone, and texts made to disturb.

use blance_accounts::Role;
use blance_testkit::{Browser, Look, Page, Sample, TestDb};

use crate::console::{Console, Person, Setup};
use crate::look::{busy, sign_in};

/// Every page and every form that has an address, with real things in it.
async fn addresses(console: &Console, sample: &Sample) -> Vec<String> {
    let rina = format!("/customers/{}", sample.rina.id);
    let provider = format!("/service/providers/{}", sample.providers[0].id.0);
    let model = format!("/service/models/{}", sample.models[0].slug);
    let one = async |sql: &'static str| -> String { console.db.one(sql).await };
    let review = one("SELECT id FROM orders WHERE state = 'needs_review' LIMIT 1").await;
    let late = one("SELECT id FROM orders WHERE alert IS NOT NULL LIMIT 1").await;
    let request = one("SELECT public_id FROM requests WHERE state = 'ok' ORDER BY id DESC LIMIT 1").await;
    let key = one("SELECT public_id FROM api_keys LIMIT 1").await;
    let mut all: Vec<String> = [
        "/",
        "/money",
        "/money/unknown",
        "/money/codes",
        "/money/codes/new",
        "/money/margin",
        "/money/compare",
        "/money/compare/skip",
        "/customers",
        "/customers/new",
        "/service/providers",
        "/service/providers/new",
        "/service/providers/new?preset=anthropic",
        "/service/models",
        "/service/models/new",
        "/service/models/new?preset=custom",
        "/service/switches",
        "/service/switches/new?scope=customer_provider",
        "/service/settings",
        "/service/settings/signup.open",
        "/service/settings/brand.name",
        "/service/health",
        "/service/health/confirm-copy",
        "/log",
        "/log?days=30",
        "/log/credit",
        "/log/audit?check=yes",
        "/log/privacy",
        "/operators",
        "/operators/invite",
        "/me",
        "/me/password",
        "/find",
        "/find?q=rina",
        "/nothing",
    ]
    .map(str::to_owned)
    .to_vec();
    let of = |base: &str, ends: &[&str]| ends.iter().map(|end| format!("{base}{end}")).collect::<Vec<_>>();
    all.extend(of(
        &rina,
        &[
            "",
            "/add",
            "/take",
            "/edit",
            "/limits",
            "/freeze",
            "/close",
            "/erase",
            "/bar",
            "/export",
            "/privacy",
            "/internal",
        ],
    ));
    all.push(format!("{rina}/keys/{key}/stop"));
    all.extend(of(&provider, &["", "/edit", "/move", "/approval", "/off", "/delete", "/keys/new"]));
    all.extend(of(&model, &["", "/edit", "/state", "/price", "/price?by=dollars", "/routes/new"]));
    all.extend([format!("/money/{review}"), format!("/money/{late}"), format!("/money/{}", sample.credited)]);
    all.extend([format!("/money/{}/take-back", sample.credited), format!("/log/{request}")]);
    all
}

/// What makes a page wider than the screen, or nothing. A phone shows such a page smaller instead of letting it scroll.
async fn too_wide(page: &Page, width: u32) -> Option<String> {
    let seen = page.run("Math.max(innerWidth, document.documentElement.scrollWidth)").await.as_u64().unwrap();
    if seen <= u64::from(width) {
        return None;
    }
    let what = page
        .run(
            "[...document.querySelectorAll('main *')].filter(e => e.getBoundingClientRect().right > \
             document.documentElement.clientWidth + 1 && !e.closest('pre')).slice(0, 4).map(e => e.tagName + '.' + \
             e.className).join(' ; ')",
        )
        .await;
    Some(format!("needs {seen}: {what}"))
}

async fn walk(browser: &Browser, who: &Person<'_>, all: &[String], widths: &[u32]) {
    let mut wide = Vec::new();
    for width in widths {
        let look = if *width < 700 { Look { width: *width, ..Look::phone() } } else { Look::size(*width, 900) };
        let page = browser.page(look.less_motion()).await;
        sign_in(&page, who).await;
        for path in all {
            page.goto(&format!("{}{path}", who.console.url)).await;
            if let Some(what) = too_wide(&page, *width).await {
                wide.push(format!("{width}: {path} {what}"));
            }
            page.take_problems().await;
        }
        page.close().await;
    }
    assert!(wide.is_empty(), "{wide:#?}");
}

/// Every address on one width. One test for each width, so that they run beside each other.
async fn every_page_fits(width: u32) {
    let Some(browser) = Browser::start().await else { return };
    let (console, sample) = busy().await;
    let ayu = console.person("ayu", Role::Owner).await;
    walk(&browser, &ayu, &addresses(&console, &sample).await, &[width]).await;
}

#[tokio::test]
async fn no_page_is_wider_than_320_pixels() {
    every_page_fits(320).await;
}

#[tokio::test]
async fn no_page_is_wider_than_360_pixels() {
    every_page_fits(360).await;
}

#[tokio::test]
async fn no_page_is_wider_than_a_tablet() {
    every_page_fits(768).await;
}

#[tokio::test]
async fn no_page_is_wider_than_a_small_laptop() {
    every_page_fits(1024).await;
}

/// The matrix of 50-web.md 0.11 asks for amounts up to Rp 999.999.999.
#[tokio::test]
async fn large_amounts_fit_on_a_phone() {
    let Some(browser) = Browser::start().await else { return };
    let db = TestDb::new();
    db.large(3_000).await;
    db.sql("UPDATE usage_hours SET cost = cost * 400, provider_cost = provider_cost * 400").await;
    db.sql("UPDATE wallets SET balance = 999999999000000").await;
    let console = Console::on(db, Setup::default()).await;
    let ayu = console.person("wati", Role::Owner).await;
    let model: String = console.db.one("SELECT slug FROM models LIMIT 1").await;
    let customer: String = console.db.one("SELECT public_id FROM users LIMIT 1").await;
    let all = ["/", "/money", "/money/margin", "/customers", "/log?days=7", "/service/providers", "/service/models"];
    let mut all = all.map(str::to_owned).to_vec();
    all.extend([format!("/service/models/{model}"), format!("/customers/{customer}")]);
    walk(&browser, &ayu, &all, &[320, 360, 390, 768]).await;
}

/// Direction signs, invisible letters, and words without an end.
async fn odd_texts_fit(width: u32) {
    let Some(browser) = Browser::start().await else { return };
    let (console, sample) = busy().await;
    let ayu = console.person("ayu", Role::Owner).await;
    let odd = format!("\u{202e}000.05 pR\u{202d}\u{2066}\u{200b}{}", "W".repeat(400));
    for sql in [
        "UPDATE users SET display_name = substr('#', 1, 60), remark = '#', state_reason = '#'",
        "UPDATE api_keys SET name = substr('#', 1, 50)",
        "UPDATE orders SET alert = '#', last_error = '#', provider_state = '#', provider_ref = '#' || id",
        "UPDATE requests SET client = '#'",
        "UPDATE job_runs SET error = '#'",
        "UPDATE providers SET remark = '#', state_reason = '#'",
        "UPDATE operator_sessions SET user_agent = '#'",
        "INSERT INTO security_events (user_id, at, kind, ip, user_agent, detail)
         SELECT id, 1798000000000, 'new_sign_in', '1.1.1.1', '#', '{}' FROM users",
    ] {
        console.db.sql(sql.replace('#', &odd)).await;
    }
    ayu.act(&format!("/customers/{}/add", sample.rina.id), &[("amount", "5.000"), ("note", &odd)]).await;
    walk(&browser, &ayu, &addresses(&console, &sample).await, &[width]).await;
}

#[tokio::test]
async fn texts_made_to_disturb_stay_in_their_place_on_a_phone() {
    odd_texts_fit(390).await;
}

#[tokio::test]
async fn texts_made_to_disturb_stay_in_their_place_on_a_desk() {
    odd_texts_fit(1360).await;
}

#[tokio::test]
async fn an_account_is_put_on_hold_with_the_keyboard_alone() {
    let Some(browser) = Browser::start().await else { return };
    let (console, sample) = busy().await;
    let ayu = console.person("ayu", Role::Owner).await;
    let page = browser.page(Look::desktop().less_motion()).await;
    sign_in(&page, &ayu).await;
    page.goto(&format!("{}/customers/{}/freeze", console.url, sample.rina.id)).await;
    for _ in 0..40 {
        if page.run("document.activeElement.id").await == "reason" {
            break;
        }
        page.press("Tab").await;
    }
    page.type_text("#reason", "Please write to us").await;
    page.press("Tab").await;
    page.type_text("#note", "odd payments").await;
    page.press("Tab").await;
    page.press("Enter").await;
    page.wait_for("#code").await;
    page.fill("#code", &ayu.code()).await;
    page.press("Enter").await;
    page.wait_for_text(".flash", "on hold").await;
    page.assert_clean().await;
}

/// art-05: after "Review the decision" the button that does it is on the first screen of a phone.
#[tokio::test]
async fn the_decision_about_a_payment_is_seen_without_scrolling() {
    let Some(browser) = Browser::start().await else { return };
    let (console, _) = busy().await;
    let ayu = console.person("ayu", Role::Owner).await;
    let review: String = console.db.one("SELECT id FROM orders WHERE state = 'needs_review' LIMIT 1").await;
    let page = browser.page(Look::phone().less_motion()).await;
    sign_in(&page, &ayu).await;
    page.goto(&format!("{}/money/{review}", console.url)).await;
    let top = "document.querySelector('.decision').getBoundingClientRect().top < innerHeight / 2";
    assert_eq!(page.run(top).await, true, "the form begins on the first screen");
    page.fill("#note", "the fee").await;
    page.click(".decision button[value=review]").await;
    page.wait_for(".decision button[value=do]").await;
    assert!(page.text("h1").await.contains("Add Rp"), "{}", page.text("h1").await);
    let seen = "(() => { const r = document.querySelector('.decision button[value=do]').getBoundingClientRect(); \
                return r.top >= 0 && r.bottom <= innerHeight })()";
    assert_eq!(page.run(seen).await, true, "the button is on the screen");
}
