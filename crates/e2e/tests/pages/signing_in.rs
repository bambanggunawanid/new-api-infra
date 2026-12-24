//! E33: the pages in front of the console, each in the state in which people meet it.

use std::time::Duration;

use blance_e2e::{PASSWORD, Stack, Visitor};
use blance_testkit::{Browser, Look, Page};
use http::Method;
use serde_json::{Value, json};

use crate::browser;
use crate::matrix::{Chooser, check, look_at, nothing_in};

/// Everything that stands before a session, with the cookies of somebody who came that far.
async fn states(stack: &Stack) -> Vec<(&'static str, Visitor)> {
    let mut states: Vec<(&str, Visitor)> = [
        "/login",
        "/login?ended=1&return_to=/app/keys",
        "/signup",
        "/forgot",
        "/forgot?sent",
        "/reset?dead",
        "/login/keep-codes?t=x",
    ]
    .map(|path| (path, stack.visitor()))
    .to_vec();
    let mut mistaken = stack.visitor();
    let sent = mistaken.ask_for_an_account("nobody-yet", "nobody-yet@example.com", PASSWORD).await;
    assert_eq!(sent.leads_to(), "/signup/verify");
    stack.outside.mail.wait_for("nobody-yet@example.com", 1).await;
    states.push(("/signup/verify", mistaken));

    // Rina has a second factor that somebody wants to be removed, another address, and has forgotten her password.
    let rina = stack.customer("rina").await;
    let mut visitor = stack.visitor();
    visitor.sign_in(&rina).await;
    visitor.add_second_factor(stack.now()).await;
    let mut half = stack.visitor();
    half.get("/login").await;
    assert_eq!(half.send("/login", &[("login", "rina"), ("password", PASSWORD)]).await.leads_to(), "/login/code");
    states.push(("/login/code", half.clone()));
    states.push(("/login/code?with=recovery", half));
    let mut desk = stack.desk("ayu").await;
    desk.act(&format!("/customers/{}/second-factor", rina.buyer.id), &[("note", "asked by phone")]).await;
    let mut asks = stack.visitor();
    asks.get("/forgot").await;
    asks.send("/forgot", &[("email", "rina@example.com")]).await.leads_to();
    for page in ["/login/keep-codes", "/reset"] {
        let link = stack.link_in_mail("rina@example.com", page, 1).await;
        let mut opens = stack.visitor();
        assert_eq!(opens.get(&link).await.leads_to(), page, "the secret leaves the address");
        states.push((page, opens));
    }
    let budi = stack.customer("budi").await;
    let mut moves = stack.visitor();
    moves.sign_in(&budi).await;
    moves.get("/app/account/email").await;
    let got = moves.send("/app/account/email", &[("email", "new@example.org")]).await;
    moves.follow(got).await;
    let code = stack.outside.mail.wait_for("new@example.org", 1).await.code(6).unwrap();
    assert!(moves.send("/app/account/email/code", &[("code", &code)]).await.status < 400);
    let link = stack.link_in_mail("budi@example.com", "/email/undo", 1).await;
    let mut old = stack.visitor();
    old.get(&link).await;
    states.push(("/email/undo", old));

    // Customers who came from the old gateway: one without an address, one who has not said where they live.
    let without =
        stack.customer_with("lama", |new| (new.email, new.verified, new.restricted_owner) = (None, false, None));
    let half = stack.customer_with("half", |new| new.restricted_owner = None);
    for person in [without.await, half.await] {
        let mut visitor = stack.visitor();
        visitor.sign_in(&person).await;
        states.push(("/app/email", visitor));
    }
    states
}

async fn page_of(browser: &Browser, stack: &Stack, visitor: &Visitor) -> Page {
    let page = browser.page(Look::desktop()).await;
    page.take_cookies(&stack.site, visitor.cookies.iter().map(|(name, value)| (name.as_str(), value.as_str()))).await;
    page
}

#[tokio::test(flavor = "multi_thread")]
async fn e33_every_page_before_the_console_keeps_the_rules_in_every_size_and_theme() {
    let stack = Stack::start().await;
    let states = states(&stack).await;
    // Whoever adds a page adds its state.
    for (method, path) in blance_web::pages().list() {
        let is_before = !path.starts_with("/app") || *path == "/app/email";
        let elsewhere = ["/confirm", "/authorize"].contains(path) || path.starts_with("/device");
        let is_there = states.iter().any(|(state, _)| state.split('?').next() == Some(path));
        assert!(method == Method::POST || !is_before || elsewhere || is_there, "{path} is not looked at");
    }
    let browser = browser().await;
    let (mut wrong, mut chooser) = (Vec::new(), Chooser::default());
    for (path, visitor) in &states {
        let page = page_of(&browser, &stack, visitor).await;
        for way in chooser.next(false) {
            look_at(&page, &format!("{}{path}", stack.site), 200, way, &mut wrong).await;
        }
        page.close().await;
    }
    nothing_in(&wrong);
}

/// The page that shows what a device claims exists only as the answer to a typed code.
#[tokio::test(flavor = "multi_thread")]
async fn e33_the_pages_for_a_device_keep_the_rules_in_every_size_and_theme() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let mut visitor = stack.visitor();
    visitor.sign_in(&rina).await;
    let browser = browser().await;
    let page = page_of(&browser, &stack, &visitor).await;
    let (mut wrong, mut chooser) = (Vec::new(), Chooser::default());
    for (number, way) in chooser.next(false).into_iter().enumerate() {
        // Somebody in another country asks: the page warns.
        let kind =
            [("content-type", "application/x-www-form-urlencoded".to_owned()), ("x-test-country", "SG".to_owned())];
        let form = "client_id=blance-cli&scope=account%3Aread+keys%3Aread+keys%3Awrite&device_name=a-server-in-another-country";
        let asked = stack.visitor().ask(Method::POST, "/oauth/device/code", &kind, Some(form)).await;
        let asked: Value = serde_json::from_str(&asked.body).unwrap();
        look_at(&page, &format!("{}/device", stack.site), 200, way, &mut wrong).await;
        page.fill("#code", asked["user_code"].as_str().unwrap_or_else(|| panic!("{asked}"))).await;
        page.click(".form button.is-wide").await;
        page.wait_for(".allow").await;
        check(&page, "/device/check", (200, 200), way, &mut wrong).await;
        if number % 2 == 0 {
            page.click("[name=answer][value=deny]").await;
        } else {
            for tick in ["[name=same_person]"] {
                if page.count(tick).await > 0 {
                    page.click(&format!("label:has({tick})")).await;
                }
            }
            // From another country the password is asked for again.
            page.fill("[name=_proof]", PASSWORD).await;
            page.click("[name=answer][value=allow]").await;
        }
        page.wait_for_url("/device/done").await;
        check(&page, "/device/done", (200, 200), way, &mut wrong).await;
        stack.advance(Duration::from_secs(5)).await;
    }
    nothing_in(&wrong);
    assert_eq!(json!(stack.db.one::<i64>("SELECT count(*) FROM device_requests").await), json!(4));
}
