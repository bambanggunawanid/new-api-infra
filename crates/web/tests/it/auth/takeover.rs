//! Attempts to get into somebody else's account, or to get its owner into the wrong one, through the pages before the
//! console.

use std::time::Duration;

use axum::http::Method;
use blance_common::Network;

use super::programs::authorize;
use super::{link, mail_with, sign_up};
use crate::stage::{Agent, Got, PASSWORD, Stage};

const NEW: &str = "bakso kuah tanpa micin";
const OTHER: &str = "Another link was opened in this browser in the meantime, so nothing was changed.";

async fn ask_link(stage: &Stage, name: &str) -> String {
    let (mut agent, address) = (stage.agent(), format!("{name}@example.com"));
    agent.get("/forgot").await;
    agent.send("/forgot", &[("email", &address)]).await;
    link(&mail_with(stage, &address, "/reset?t=").await, "/reset?t=")
}

async fn sign_in(agent: &mut Agent, name: &str, password: &str) -> Got {
    agent.get("/login").await;
    agent.send("/login", &[("login", name), ("password", password)]).await
}

/// A thief opens his own link in the victim's browser while she chooses a password. Her form must not set his.
#[tokio::test]
async fn a_reset_form_never_changes_another_account_than_the_one_it_names() {
    let stage = Stage::open().await;
    stage.customer("rina").await;
    stage.customer("mallory").await;
    let (hers, his) = (ask_link(&stage, "rina").await, ask_link(&stage, "mallory").await);
    let mut rina = stage.agent();
    let page = rina.open(&hers).await;
    assert!(page.words().contains("For the account rina."));
    let tab = rina.page.clone();
    // Another website leads a second tab there: a GET from elsewhere, for which a Lax cookie is sent and set.
    let cross = [("sec-fetch-site", "cross-site".to_owned()), ("referer", "https://evil.example/".to_owned())];
    rina.ask(Method::GET, &his, &cross, None).await;
    rina.page = tab;
    let got = rina.send("/reset", &[("password", NEW)]).await;
    assert_eq!(got.leads_to(), "/reset");
    let page = rina.follow(got).await;
    assert!(page.text(".auth-says").starts_with(OTHER) && page.words().contains("For the account mallory."));
    let changed: i64 = stage.db.one("SELECT count(*) FROM users WHERE password_changed_at IS NOT NULL").await;
    assert_eq!(changed, 0);
    // Her own link still works.
    rina.open(&hers).await;
    let got = rina.send("/reset", &[("password", NEW)]).await;
    assert_eq!(rina.follow(got).await.attr("#login", "value").as_deref(), Some("rina"));
    assert_eq!(sign_in(&mut stage.agent(), "rina", NEW).await.leads_to(), "/app");
}

/// The other two links that are answered with a button are bound in the same way.
#[tokio::test]
async fn a_button_behind_a_link_acts_only_for_its_own_link() {
    let stage = Stage::open().await;
    for name in ["rina", "budi"] {
        stage.customer(name).await;
        let agent = stage.agent_of(name).await;
        let visit = stage.accounts.visit(&agent.cookie_header(), &Network::local()).await.unwrap().unwrap();
        let new = format!("{name}@example.org");
        stage.accounts.change_email(&visit, &new).await.unwrap();
        let code = mail_with(&stage, &new, "Enter this code").await.code(6).unwrap();
        stage.accounts.confirm_email(&visit, &code).await.unwrap();
    }
    let undo = async |name: &str| {
        link(&mail_with(&stage, &format!("{name}@example.com"), "/email/undo").await, "/email/undo?t=")
    };
    let mut rina = stage.agent();
    rina.open(&undo("rina").await).await;
    let tab = rina.page.clone();
    rina.open(&undo("budi").await).await;
    rina.page = tab;
    let got = rina.send("/email/undo", &[]).await;
    assert_eq!(got.leads_to(), "/email/undo");
    assert!(rina.follow(got).await.text(".auth-says").starts_with(OTHER));
    let forced: i64 = stage.db.one("SELECT count(*) FROM users WHERE must_reset = 1").await;
    assert_eq!(forced, 0, "nobody's address was changed");
    assert_eq!(rina.send("/email/undo", &[]).await.leads_to(), "/reset", "the page that is shown now works");
}

/// The mailbox holds two links: the newest works, and the older one is opened in another tab.
#[tokio::test]
async fn an_old_dead_link_does_not_spoil_the_form_of_the_good_one() {
    let stage = Stage::open().await;
    stage.customer("rina").await;
    let (old, good) = (ask_link(&stage, "rina").await, ask_link(&stage, "rina").await);
    let mut rina = stage.agent();
    rina.open(&good).await;
    let tab = rina.page.clone();
    let dead = rina.open(&old).await;
    assert_eq!(dead.text("h1"), "This link no longer works");
    rina.page = tab;
    let got = rina.send("/reset", &[("password", NEW)]).await;
    assert_eq!(got.leads_to(), "/login");
}

/// A link from anywhere, made up or real, takes nothing away from a sign-up in another tab.
#[tokio::test]
async fn a_link_does_not_end_a_sign_up_that_waits_for_its_code() {
    let stage = Stage::open().await;
    stage.customer("mallory").await;
    let real = ask_link(&stage, "mallory").await;
    let mut agent = stage.agent();
    sign_up(&mut agent, "budi", "budi@example.com").await;
    let tab = agent.page.clone();
    agent.get(&format!("/reset?t={}", "A".repeat(43))).await;
    agent.open(&real).await;
    agent.page = tab;
    let code = mail_with(&stage, "budi@example.com", "Enter this code").await.code(6).unwrap();
    assert_eq!(agent.send("/signup/verify", &[("code", &code)]).await.leads_to(), "/app");
}

/// 4.8 of the plan for accounts: strangers fill the strangers' bucket, the customer's own browser has its own, also after
/// "Sign out".
#[tokio::test]
async fn strangers_do_not_lock_out_a_browser_that_signed_out_properly() {
    let stage = Stage::open().await;
    stage.customer("rina").await;
    let mut hers = stage.agent();
    assert_eq!(sign_in(&mut hers, "rina", PASSWORD).await.leads_to(), "/app");
    hers.get("/device").await;
    let got = hers.send("/logout", &[]).await;
    assert!(!got.header("clear-site-data").contains("cookies"), "the browser stays known");
    assert!(!hers.cookies.contains_key("__Host-session") && hers.cookies.contains_key("__Host-known"));
    for n in 0..20 {
        let mut stranger = stage.agent();
        stranger.headers.push(("x-real-ip", format!("198.51.100.{n}")));
        sign_in(&mut stranger, "rina", "wrong").await;
    }
    assert_eq!(sign_in(&mut stage.agent(), "rina", PASSWORD).await.status, 429);
    assert_eq!(sign_in(&mut hers, "rina", PASSWORD).await.leads_to(), "/app");
}

/// Every page sets the cookie of its form again.
#[tokio::test]
async fn a_form_works_for_an_hour_after_it_was_opened_and_not_after_the_first_visit() {
    let stage = Stage::open().await;
    stage.customer("rina").await;
    let mut agent = stage.agent();
    agent.get("/login").await;
    let page = agent.get("/login").await;
    let cookie = page.header("set-cookie");
    assert!(cookie.starts_with("__Host-pre=") && cookie.contains("Max-Age=3600"), "{cookie}");
}

/// Our own page must not say "somebody asked to remove your second factor" to whoever opens a made-up link.
#[tokio::test]
async fn a_made_up_link_raises_no_alarm_on_our_own_page() {
    let stage = Stage::open().await;
    for path in ["/reset", "/email/undo", "/login/keep-codes"] {
        let page = stage.agent().open(&format!("{path}?t={}", "A".repeat(43))).await;
        assert_eq!(page.text("h1"), "This link no longer works", "{path}");
    }
}

/// A browser that is signed in as somebody else uses a link.
#[tokio::test]
async fn a_session_that_the_browser_forgets_ends_on_the_server_too() {
    let stage = Stage::open().await;
    stage.customer("rina").await;
    stage.customer("budi").await;
    let link = ask_link(&stage, "rina").await;
    let mut agent = stage.agent();
    sign_in(&mut agent, "budi", PASSWORD).await;
    let copy = agent.clone();
    agent.open(&link).await;
    assert_eq!(agent.send("/reset", &[("password", NEW)]).await.leads_to(), "/login");
    assert!(!agent.cookies.contains_key("__Host-session"));
    stage.db.clock.advance(Duration::from_secs(24 * 3_600 - 60));
    let got = copy.clone().get("/device").await;
    assert_eq!(got.status, 303, "a copy of the cookie opens nothing, although no browser has it any more");
}

/// Two tabs with the sign-in page: the second one still leads where its form says.
#[tokio::test]
async fn the_second_tab_goes_where_it_wanted() {
    let stage = Stage::open().await;
    stage.customer("rina").await;
    let mut agent = stage.agent();
    agent.open(&authorize("pc")).await;
    let tab = agent.page.clone();
    sign_in(&mut agent, "rina", PASSWORD).await;
    agent.page = tab;
    let got = agent.send("/login", &[("login", "rina"), ("password", PASSWORD)]).await;
    assert!(got.leads_to().starts_with("/authorize"));
}
