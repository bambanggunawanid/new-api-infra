//! `/forgot`, `/reset`, `/email/undo`.

use std::time::Duration;

use blance_accounts::operators::By;
use blance_accounts::people::FORGOT_SAID;
use blance_common::Network;

use super::{link, mail, mail_with};
use crate::stage::{PASSWORD, Plan, Stage};

const NEW: &str = "bakso kuah tanpa micin";

#[tokio::test]
async fn par_027_the_answer_is_the_same_whether_or_not_the_account_exists() {
    let stage = Stage::open().await;
    stage.customer("rina").await;
    let mut pages = Vec::new();
    for email in ["rina@example.com", "nobody@example.com"] {
        let mut agent = stage.agent();
        agent.get("/forgot").await;
        let got = agent.send("/forgot", &[("email", email)]).await;
        let page = agent.follow(got).await;
        assert!(page.words().contains(FORGOT_SAID));
        pages.push(page.words());
    }
    assert_eq!(pages[0], pages[1]);
    stage.settle().await;
    assert_eq!((stage.smtp.mails_to("rina@example.com").len(), stage.smtp.mails().len()), (1, 1));
    let mut agent = stage.agent();
    agent.get("/forgot").await;
    let got = agent.send("/forgot", &[("email", "rina")]).await;
    assert_eq!((got.status, got.error("email").is_empty()), (422, false));
    let without = Plan { mail: false, ..Plan::default() }.open().await;
    let page = without.agent().get("/forgot").await;
    assert!(page.words().contains("We cannot send reset links at the moment. Write to help@example.com"));
    assert_eq!(page.count("main form"), 0);
}

/// E03 and PAR-028, PAR-029.
#[tokio::test]
async fn a_link_opens_once_leaves_the_address_and_ends_every_sign_in() {
    let stage = Stage::open().await;
    stage.customer("rina").await;
    let mut signed_in = stage.agent_of("rina").await;
    let mut agent = stage.agent();
    agent.get("/forgot").await;
    agent.send("/forgot", &[("email", "rina@example.com")]).await;
    let first = link(&mail(&stage, "rina@example.com").await, "/reset?t=");
    let mut other = stage.agent();
    let got = other.get(&first).await;
    assert_eq!(got.leads_to(), "/reset");
    assert_eq!((got.header("cache-control"), got.body.as_str()), ("no-store", ""));
    let page = other.follow(got).await;
    assert_eq!((page.header("referrer-policy"), page.text("h1").as_str()), ("same-origin", "Choose a new password"));
    assert_eq!(page.attr("#password", "autocomplete").as_deref(), Some("new-password"));
    assert_eq!(page.attr("[name=username]", "value").as_deref(), Some("rina"), "password managers know the account");
    let got = other.send("/reset", &[("password", "short")]).await;
    assert_eq!(got.status, 422);
    assert!(got.error("password").contains("12"), "{}", got.error("password"));
    let got = other.send("/reset", &[("password", NEW)]).await;
    assert_eq!(got.leads_to(), "/login", "nobody is signed in by a link");
    let page = other.follow(got).await;
    assert!(page.words().contains("Your password is saved. Sign in with it."));
    assert_eq!(page.attr("#login", "value").as_deref(), Some("rina"));
    assert_eq!(other.send("/login", &[("password", NEW)]).await.leads_to(), "/app");
    assert_eq!(
        signed_in.get("/confirm").await.leads_to(),
        "/login?ended=1&return_to=/confirm",
        "every other session has ended"
    );
    for dead in [first.as_str(), "/reset", "/reset?t=x"] {
        let page = stage.agent().open(dead).await;
        assert_eq!((page.status, page.text("h1").as_str()), (200, "This link no longer works"), "{dead}");
    }
}

#[tokio::test]
async fn a_link_is_dead_after_half_an_hour() {
    let stage = Stage::open().await;
    stage.customer("rina").await;
    let mut agent = stage.agent();
    agent.get("/forgot").await;
    agent.send("/forgot", &[("email", "rina@example.com")]).await;
    let link = link(&mail(&stage, "rina@example.com").await, "/reset?t=");
    agent.open(&link).await;
    stage.db.clock.advance(Duration::from_secs(31 * 60));
    let got = agent.send("/reset", &[("password", NEW)]).await;
    assert!(agent.follow(got).await.words().contains("This link no longer works"));
}

#[tokio::test]
async fn an_account_made_by_us_begins_with_its_own_password() {
    let stage = Stage::open().await;
    let new = blance_accounts::customers::NewAccount {
        username: "toko".to_owned(),
        display_name: "Toko".to_owned(),
        email: Some("toko@example.com".to_owned()),
        country: blance_common::Country::parse("ID").unwrap(),
        kind: blance_store::names::AccountKind::Company,
        restricted_owner: false,
    };
    let (_, first) = stage.accounts.create_customer(By::host("ayu"), new, "by phone".to_owned()).await.unwrap();
    let mut agent = stage.agent();
    let page = agent.open(first.link.expose()).await;
    assert_eq!(page.text("h1"), "Choose your password");
    let got = agent.send("/reset", &[("password", NEW)]).await;
    agent.follow(got).await;
    let got = agent.send("/login", &[("password", NEW)]).await;
    assert_eq!(got.leads_to(), "/app");
    let page = agent.open("/app/email").await;
    assert_eq!(page.attr("#email", "value").as_deref(), Some("toko@example.com"), "what we know is filled in");
}

/// E03
#[tokio::test]
async fn the_old_address_can_bring_itself_back_and_asks_for_a_new_password_at_once() {
    let stage = Stage::open().await;
    stage.customer("rina").await;
    let mut agent = stage.agent_of("rina").await;
    let visit = stage.accounts.visit(&agent.cookie_header(), &Network::local()).await.unwrap().unwrap();
    stage.accounts.change_email(&visit, "thief@example.org").await.unwrap();
    let code = mail(&stage, "thief@example.org").await.code(6).unwrap();
    stage.accounts.confirm_email(&visit, &code).await.unwrap();
    let link = link(&mail_with(&stage, "rina@example.com", "/email/undo").await, "/email/undo?t=");
    let mut owner = stage.agent();
    let got = owner.get(&link).await;
    assert_eq!(got.leads_to(), "/email/undo");
    let page = owner.follow(got).await;
    assert!(page.words().contains("r…@example.com becomes the address of your account again."));
    let got = owner.send("/email/undo", &[]).await;
    assert_eq!(got.leads_to(), "/reset");
    let page = owner.follow(got).await;
    assert!(page.words().contains("Your old address is back. Choose a new password now."));
    assert_eq!(agent.get("/confirm").await.leads_to(), "/login?ended=1&return_to=/confirm");
    assert_eq!(owner.send("/reset", &[("password", NEW)]).await.leads_to(), "/login");
    assert!(stage.agent().open(&link).await.words().contains("This link no longer works"));
    let mut thief = stage.agent();
    thief.get("/login").await;
    let got = thief.send("/login", &[("login", "rina"), ("password", PASSWORD)]).await;
    assert_eq!(got.text(".auth-says"), "The username or password is wrong.");
}
