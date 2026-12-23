//! `/login`, `/login/code`, `/confirm`, `/logout`.

use std::time::Duration;

use blance_common::Network;
use blance_testkit::authenticator_code;

use super::{link, mail_with};
use crate::stage::{Agent, PASSWORD, Plan, Stage};

/// Switches the second factor on and gives its secret and the recovery codes.
pub async fn second_factor(stage: &Stage, agent: &mut Agent) -> (String, Vec<String>) {
    let headers = agent.cookie_header();
    let visit = stage.accounts.visit(&headers, &Network::local()).await.unwrap().unwrap();
    let setup = stage.accounts.start_codes(&visit).await.unwrap();
    let secret = setup.secret.expose().clone();
    let code = authenticator_code(&secret, stage.db.store.now());
    let codes = stage.accounts.finish_codes(&visit, &code).await.unwrap();
    (secret, codes.value.0.iter().map(|code| code.expose().clone()).collect())
}

#[tokio::test]
async fn par_019_a_wrong_password_and_an_unknown_name_get_the_same_page() {
    let stage = Stage::open().await;
    stage.customer("rina").await;
    let mut pages = Vec::new();
    for name in ["rina", "nobody"] {
        let mut agent = stage.agent();
        agent.get("/login").await;
        let got = agent.send("/login", &[("login", name), ("password", "wrong wrong wrong")]).await;
        assert_eq!((got.status, got.text(".auth-says")), (422, "The username or password is wrong.".to_owned()));
        assert_eq!(got.attr("#login", "value").as_deref(), Some(name), "what was typed is still there");
        assert_eq!(got.attr("#password", "value"), None, "a password never comes back");
        let headers: Vec<_> = got.headers.keys().map(ToString::to_string).collect();
        pages.push((got.words(), headers, got.count("form")));
    }
    assert_eq!(pages[0], pages[1]);
}

#[tokio::test]
async fn par_019_what_is_missing_is_said_at_its_field_and_gets_the_focus() {
    let stage = Stage::open().await;
    let mut agent = stage.agent();
    let page = agent.get("/login").await;
    assert_eq!(page.attr("#login", "autocomplete").as_deref(), Some("username"));
    assert_eq!(page.attr("#password", "autocomplete").as_deref(), Some("current-password"));
    let got = agent.send("/login", &[("login", ""), ("password", "x")]).await;
    assert_eq!((got.status, got.error("login")), (422, "Enter your username or e-mail.".to_owned()));
    assert!(got.attr("#login", "autofocus").is_some());
    let got = agent.send("/login", &[("login", "rina"), ("password", "")]).await;
    assert_eq!(got.error("password"), "Enter your password.");
    assert!(got.attr("#password", "autofocus").is_some());
}

#[tokio::test]
async fn the_links_follow_what_works_now() {
    let without = Plan { mail: false, ..Plan::default() }.open().await;
    let page = without.agent().get("/login").await;
    assert_eq!((page.count("main a[href='/forgot']"), page.count("main a[href='/signup']")), (0, 0));
    let stage = Stage::open().await;
    let page = stage.agent().get("/login").await;
    assert_eq!((page.count("main a[href='/forgot']"), page.count("main a[href='/signup']")), (1, 1));
    stage.set("signup.open", serde_json::json!(false)).await;
    let page = stage.agent().get("/login").await;
    assert_eq!((page.count("main a[href='/forgot']"), page.count("main a[href='/signup']")), (1, 0));
}

#[tokio::test]
async fn an_account_on_hold_is_named_only_after_the_right_password() {
    let stage = Stage::open().await;
    stage.customer("rina").await;
    stage.db.sql("UPDATE users SET state = 'frozen', on_hold = 'x'").await;
    let mut agent = stage.agent();
    agent.get("/login").await;
    let wrong = agent.send("/login", &[("login", "rina"), ("password", "wrong")]).await;
    assert_eq!(wrong.text(".auth-says"), "The username or password is wrong.");
    let right = agent.send("/login", &[("login", "rina"), ("password", PASSWORD)]).await;
    assert_eq!((right.status, right.text(".auth-says")), (403, "This account is on hold. Contact support.".to_owned()));
}

#[tokio::test]
async fn after_some_wrong_passwords_the_bot_check_comes_with_its_own_policy_and_then_a_wait() {
    let stage = Plan { turnstile: true, ..Plan::default() }.open().await;
    stage.customer("rina").await;
    let mut agent = stage.agent();
    let first = agent.get("/login").await;
    assert!(!first.header("content-security-policy").contains("cloudflare"), "nobody else's script without need");
    assert_eq!(first.count("script[src*=cloudflare]"), 0);
    let mut got = first;
    for _ in 0..6 {
        got = agent.send("/login", &[("login", "rina"), ("password", "wrong")]).await;
    }
    assert_eq!(got.text(".auth-says"), "Confirm that you are a person, then sign in.");
    assert!(got.header("content-security-policy").contains("frame-src https://challenges.cloudflare.com"));
    assert_eq!(got.attr(".cf-turnstile", "data-action").as_deref(), Some("login"));
    assert!(got.text("noscript").contains("needs JavaScript") || got.body.contains("needs JavaScript once"));
    let token = stage.turnstile.token("login");
    let fields = [("login", "rina"), ("password", PASSWORD), ("cf-turnstile-response", token.as_str())];
    assert_eq!(agent.send("/login", &fields).await.leads_to(), "/app");
    // A strange browser that goes on is told how long to wait.
    let mut other = stage.agent();
    other.get("/login").await;
    for _ in 0..30 {
        let token = stage.turnstile.token("login");
        let fields = [("login", "rina"), ("password", "wrong"), ("cf-turnstile-response", token.as_str())];
        got = other.send("/login", &fields).await;
    }
    assert_eq!(got.status, 429);
    assert!(got.text(".auth-says").starts_with("Too many attempts. Try again in"), "{}", got.text(".auth-says"));
}

#[tokio::test]
async fn par_032_the_second_factor_asks_for_a_code_or_a_recovery_code() {
    let stage = Stage::open().await;
    stage.customer("rina").await;
    let mut first = stage.agent_of("rina").await;
    let (secret, recovery) = second_factor(&stage, &mut first).await;
    let password = [("login", "rina"), ("password", PASSWORD)];

    let mut agent = stage.agent();
    let got = agent.get("/login/code").await;
    assert_eq!(got.leads_to(), "/login", "there is nothing to finish");
    assert!(agent.follow(got).await.text(".auth-says").contains("This sign-in has expired."));
    agent.get("/login?return_to=/app/keys").await;
    let got = agent.send("/login", &password).await;
    assert_eq!(got.leads_to(), "/login/code");
    assert!(!agent.cookies.contains_key("__Host-session"), "no session yet");
    let page = agent.follow(got).await;
    assert_eq!(page.attr("#code", "autocomplete").as_deref(), Some("one-time-code"));
    let got = agent.send("/login/code", &[("code", "000000")]).await;
    assert_eq!(got.status, 422);
    assert!(got.error("code").starts_with("That code is not right."));
    stage.db.clock.advance(Duration::from_secs(60));
    let code = authenticator_code(&secret, stage.db.store.now());
    assert_eq!(agent.send("/login/code", &[("code", &code)]).await.leads_to(), "/app/keys");

    let mut agent = stage.agent();
    agent.get("/login").await;
    let got = agent.send("/login", &password).await;
    agent.follow(got).await;
    let page = agent.get("/login/code?with=recovery").await;
    assert_eq!(page.text("label[for=code]"), "Recovery code");
    let got = agent.send("/login/code", &[("code", "wrong")]).await;
    assert_eq!(got.text("label[for=code]"), "Recovery code", "it stays with the recovery code");
    assert_eq!(agent.send("/login/code", &[("code", &recovery[0])]).await.leads_to(), "/app");
}

#[tokio::test]
async fn the_link_in_the_mail_keeps_the_second_factor() {
    let stage = Stage::open().await;
    let rina = stage.customer("rina").await;
    let mut agent = stage.agent_of("rina").await;
    second_factor(&stage, &mut agent).await;
    let by = blance_accounts::operators::By::host("ayu");
    stage.accounts.start_totp_removal(by, rina.id, "asked by phone".to_owned()).await.unwrap();
    let mail = mail_with(&stage, &rina.email, "keep-codes").await;
    let mut other = stage.agent();
    let got = other.get(&link(&mail, "keep-codes")).await;
    assert_eq!(got.leads_to(), "/login/keep-codes", "the secret leaves the address");
    let page = other.follow(got).await;
    assert_eq!((page.status, page.header("referrer-policy")), (200, "same-origin"));
    let left: i64 = stage.db.one("SELECT count(*) FROM totp WHERE reset_after IS NOT NULL").await;
    assert_eq!(left, 1, "opening it changes nothing");
    let got = other.send("/login/keep-codes", &[]).await;
    assert_eq!(got.leads_to(), "/forgot");
    assert!(other.follow(got).await.words().contains("Two-factor sign-in stays on."));
    let left: i64 = stage.db.one("SELECT count(*) FROM totp WHERE reset_after IS NOT NULL").await;
    assert_eq!(left, 0);
    for dead in ["/login/keep-codes?t=x", "/login/keep-codes"] {
        assert!(stage.agent().open(dead).await.words().contains("This link no longer works"), "{dead}");
    }
}

#[tokio::test]
async fn confirm_asks_once_and_goes_on() {
    let stage = Stage::open().await;
    stage.customer("rina").await;
    let mut agent = stage.agent_of("rina").await;
    assert_eq!(agent.get("/confirm?next=/app/account/2fa").await.leads_to(), "/app/account/2fa", "still fresh");
    stage.db.clock.advance(Duration::from_secs(16 * 60));
    let page = agent.get("/confirm?next=/app/account/2fa").await;
    assert_eq!((page.status, page.text("h1")), (200, "Confirm that it is you".to_owned()));
    assert_eq!(page.count("nav.places a[href='/app/keys']"), 0, "a step before the console has no navigation");
    let got = agent.send("/confirm", &[("_proof", "")]).await;
    assert_eq!((got.status, got.error("_proof")), (422, "Enter your password.".to_owned()));
    let got = agent.send("/confirm", &[("_proof", "wrong")]).await;
    assert_eq!(got.error("_proof"), "That password is wrong.");
    assert_eq!(agent.send("/confirm", &[("_proof", PASSWORD)]).await.leads_to(), "/app/account/2fa");
    stage.db.clock.advance(Duration::from_secs(16 * 60));
    let page = agent.get("/confirm?next=https://evil.example").await;
    assert_eq!(page.attr("[name=next]", "value").as_deref(), Some("/app/account"));
    let form = agent.form("/confirm", &[("next", "//evil.example"), ("_proof", PASSWORD)]);
    assert_eq!(agent.post("/confirm", &form).await.leads_to(), "/app/account");
}

#[tokio::test]
async fn signing_out_ends_the_session_and_empties_the_browser() {
    let stage = Stage::open().await;
    stage.customer("rina").await;
    let mut agent = stage.agent_of("rina").await;
    stage.db.clock.advance(Duration::from_secs(16 * 60));
    agent.get("/confirm").await;
    let old = agent.clone();
    let got = agent.send("/logout", &[]).await;
    assert_eq!((got.leads_to(), got.header("clear-site-data")), ("/login?ended=out", "\"cookies\", \"storage\""));
    assert!(agent.follow(got).await.words().contains("You are signed out."));
    assert_eq!(
        old.clone().get("/confirm").await.leads_to(),
        "/login?ended=1&return_to=/confirm",
        "the old cookie opens nothing"
    );
}
