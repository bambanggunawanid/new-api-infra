//! E01 and E33 with the check against robots (`TURNSTILE_SITE_KEY`): its script comes from another house, so the browser is
//! led to the stand-in, and the content security policy decides as in service whether the page may load it.

use blance_e2e::{PASSWORD, Plan, Stack};
use blance_testkit::{Look, Page};

use crate::browser;
use crate::matrix::{Chooser, check, look_at, nothing_in};

const HOUSE: &str = "https://challenges.cloudflare.com";
const ANSWER: &str = "document.querySelector('[name=\"cf-turnstile-response\"]')?.value ?? ''";

async fn start() -> Stack {
    Plan { turnstile: true, ..Plan::default() }.start().await
}

async fn window(stack: &Stack, browser: &blance_testkit::Browser) -> Page {
    let page = browser.page(Look::desktop()).await;
    page.lead(HOUSE, &stack.outside.turnstile.url()).await;
    page
}

/// The widget stands there and has filled in its answer. Its frame is loaded: the policy lets it in.
async fn is_checked(page: &Page, wrong: &mut Vec<String>, name: &str) {
    page.wait_for(".cf-turnstile iframe").await;
    if page.run(ANSWER).await.as_str().is_none_or(str::is_empty) {
        wrong.push(format!("{name}: the check gave no answer"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn e33_the_pages_with_the_check_against_robots_keep_the_rules() {
    let stack = start().await;
    let page = window(&stack, &browser().await).await;
    let (mut wrong, mut chooser) = (Vec::new(), Chooser::default());
    let mut tried = 0;
    for path in ["/signup", "/forgot"] {
        for way in chooser.next(false) {
            look_at(&page, &format!("{}{path}", stack.site), 200, way, &mut wrong).await;
            if way.scripts {
                is_checked(&page, &mut wrong, path).await;
                check(&page, path, (200, 200), way, &mut wrong).await;
            } else {
                assert!(page.text("main").await.contains("Turn on JavaScript"), "{path} says why it cannot go on");
            }
            tried += usize::from(way.scripts);
        }
    }
    assert!(tried >= 4, "{tried}");

    // After many wrong passwords from this place the sign-in asks too.
    let mut stranger = stack.visitor();
    for number in 0..40 {
        stranger.get("/login").await;
        let name = format!("nobody{number}");
        stranger.send("/login", &[("login", &name), ("password", "wrong password 1")]).await;
    }
    stack.customer("rina").await;
    for way in chooser.next(false).into_iter().filter(|way| way.scripts) {
        look_at(&page, &format!("{}/login", stack.site), 200, way, &mut wrong).await;
        page.fill("[name=login]", "rina").await;
        page.fill("[name=password]", PASSWORD).await;
        page.take_problems().await;
        page.click(".form button.is-wide").await;
        page.wait_for(".cf-turnstile").await;
        is_checked(&page, &mut wrong, "the sign-in").await;
        let status = u16::try_from(
            page.run("performance.getEntriesByType('navigation')[0].responseStatus").await.as_u64().unwrap(),
        )
        .unwrap();
        check(&page, "the sign-in with a check", (status, status), way, &mut wrong).await;
    }
    page.fill("[name=password]", PASSWORD).await;
    page.click(".form button.is-wide").await;
    page.wait_for_url("/app").await;
    nothing_in(&wrong);
}

#[tokio::test(flavor = "multi_thread")]
async fn e01_somebody_makes_an_account_past_the_check_against_robots_and_nobody_without_it() {
    let stack = start().await;
    // A program that leaves the check out gets no code, whatever else it sends.
    let mut robot = stack.visitor();
    let got = robot.ask_for_an_account("robot", "robot@example.com", PASSWORD).await;
    assert_ne!(got.status, 303, "{}", got.words());
    let page = window(&stack, &browser().await).await;
    page.goto(&format!("{}/signup", stack.site)).await;
    page.fill("#username", "budi").await;
    page.fill("#email", "budi@example.com").await;
    page.fill("#password", PASSWORD).await;
    page.click("label:has([value=person])").await;
    page.click("label:has([name=terms])").await;
    page.wait_for(".cf-turnstile iframe").await;
    page.click(".form button.is-wide").await;
    page.wait_for_url("/signup/verify").await;
    let code = stack.outside.mail.wait_for("budi@example.com", 1).await.code(6).unwrap();
    page.wait_for_text(".lead", "We sent a 6-digit code").await;
    page.fill("#code", &code).await;
    page.click(".form button.is-wide").await;
    page.wait_for_url("/app").await;
    page.assert_clean().await;
    // A forgotten password goes the same way.
    page.goto(&format!("{}/forgot", stack.site)).await;
    page.wait_for(".cf-turnstile iframe").await;
    page.fill("[name=email]", "budi@example.com").await;
    page.click(".form button.is-wide").await;
    stack.link_in_mail("budi@example.com", "/reset", 1).await;
    assert_eq!(stack.db.one::<i64>("SELECT count(*) FROM users").await, 1);
    assert!(stack.outside.mail.mails_to("robot@example.com").is_empty());
}
