//! The common ground: what holds for every page, whoever writes it.

use axum::http::Method;
use blance_testkit::Browser;
use blance_web::base::{Anybody, Broken, Console, F, Limit, Outcome, Pages, Sent, SentByScript, Who as _};
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;

use crate::stage::{Agent, PASSWORD, Plan, Stage};

#[derive(Default, Deserialize)]
#[serde(default)]
struct Wish {
    name: String,
}

/// Pages that only these tests have.
fn own_pages() -> Pages {
    async fn frame(who: Console) -> Outcome {
        let mut broken = Broken::new(&who);
        let gone: Option<u32> = broken.or("models", Err::<u32, _>("no such table"));
        assert!(gone.is_none());
        let data = json!({ "broken": broken, "name": F::<String>::new("a"), "proof": null });
        Ok(who.page("A page").show("web/keys/delete.html", with_key(data)).await)
    }
    async fn change(form: Sent<Console, Wish>) -> Outcome {
        if form.who.visit.confirmed(form.who.web().store.now(), 15) {
            let words = format!("{} by {}", form.fields.name, form.once.unwrap_or_default().len());
            return Ok(form.who.changed("/app/test", &words, "key_1"));
        }
        let proof = form.who.ask_proof().await?;
        Ok(form.who.go(&format!("/app/test?{}={}", proof.with, proof.error.unwrap_or_default().len())))
    }
    async fn script(sent: SentByScript<Console, serde_json::Value>) -> Outcome {
        sent.who.allow(Limit { name: "test", most: 2, per: Duration::from_secs(60) }, "a")?;
        Ok(sent.who.go("/app/test?by=script"))
    }
    async fn anybody(form: Sent<Anybody, Wish>) -> Outcome {
        Ok(form.who.go("/app/test?by=anybody"))
    }
    fn with_key(mut data: serde_json::Value) -> serde_json::Value {
        data["k"] =
            json!({ "id": "key_1", "name": "shop", "tile": 1, "version": 1, "running": 0, "left_idr_micro": 0 });
        data
    }
    blance_web::pages()
        .get("/app/test", frame)
        .post("/app/test", change)
        .post("/app/test/script", script)
        .post("/app/test/anybody", anybody)
}

async fn stage() -> Stage {
    Plan { pages: own_pages, ..Plan::default() }.open().await
}

fn token(agent: &Agent) -> String {
    agent.form("/logout", &[])
}

/// PAR-003
#[tokio::test]
async fn whoever_is_not_signed_in_goes_to_the_sign_in_page_and_comes_back_with_the_filters() {
    let stage = stage().await;
    stage.customer("rina").await;
    let mut agent = stage.agent();
    let got = agent.get("/app/test?state=paused&q=a+b").await;
    assert_eq!(got.leads_to(), "/login?return_to=/app/test%3Fstate%3Dpaused%26q%3Da%2Bb");
    let page = agent.follow(got).await;
    assert_eq!(page.text("h1"), "Sign in");
    let got = agent.send("/login", &[("login", "rina"), ("password", PASSWORD)]).await;
    assert_eq!(got.leads_to(), "/app/test?state=paused&q=a+b");
    let page = agent.follow(got).await;
    assert_eq!((page.status, page.text("title").as_str()), (200, "A page · BlanceAI"));
    // The sign-in page has nothing to offer to somebody who is signed in.
    assert_eq!(agent.get("/login?return_to=/app/test").await.leads_to(), "/app/test");
    assert_eq!(agent.get("/login?return_to=https://evil.example").await.leads_to(), "/app");
}

/// PAR-014
#[tokio::test]
async fn a_session_that_ended_says_so_and_a_failed_database_is_no_sign_out() {
    let stage = stage().await;
    stage.customer("rina").await;
    let mut agent = stage.agent_of("rina").await;
    stage.db.sql("UPDATE sessions SET ended_at = created_at, end_reason = 'signed_out'").await;
    let got = agent.get("/app/test").await;
    assert_eq!(got.leads_to(), "/login?ended=1&return_to=/app/test");
    let page = agent.follow(got).await;
    assert!(page.words().contains("Your session has ended. Sign in again."));
    assert!(!agent.cookies.contains_key("__Host-session"));

    let mut agent = stage.agent_of("rina").await;
    let before = agent.cookies["__Host-session"].clone();
    stage.db.sql("ALTER TABLE sessions RENAME TO sessions_away").await;
    let got = agent.get("/app/test").await;
    assert_eq!((got.status, got.header("location")), (500, ""), "{}", got.words());
    assert_eq!(agent.cookies["__Host-session"], before);
    stage.db.sql("ALTER TABLE sessions_away RENAME TO sessions").await;
    assert_eq!(agent.get("/app/test").await.status, 200);
}

#[tokio::test]
async fn every_answer_has_the_headers_the_request_id_and_no_place_in_a_cache() {
    let stage = stage().await;
    stage.customer("rina").await;
    let mut agent = stage.agent_of("rina").await;
    agent.headers.push(("x-request-id", "edge-12345".to_owned()));
    for (path, status) in [("/app/test", 200), ("/login", 303)] {
        let got = agent.get(path).await;
        assert_eq!((got.status, got.header("x-request-id")), (status, "edge-12345"), "{path}");
        assert_eq!((got.header("cache-control"), got.header("x-robots-tag")), ("no-store", "noindex"));
        assert!(got.header("content-security-policy").contains("trusted-types blance"));
        assert_eq!(got.header("x-frame-options"), "DENY");
    }
}

/// PAR-004, PAR-005
#[tokio::test]
async fn a_page_has_the_balance_the_label_for_buying_and_the_count_of_stopped_keys() {
    let stage = Plan { sample: true, pages: own_pages, ..Plan::default() }.open().await;
    let mut agent = stage.agent_of("rina").await;
    let page = agent.get("/app/test").await;
    assert_eq!(page.text("#balance"), "Rp\u{a0}202.268");
    assert_eq!(page.text("#keys-stopped"), "1 stopped");
    assert_eq!(page.count("svg.tile-line, .credit-line svg"), 1);
    assert_eq!(page.text("a.credit"), "Balance Rp\u{a0}202.268 Add credit");
    assert_eq!(page.attr("a.credit", "href").as_deref(), Some("/app/money"));
    assert_eq!(
        page.text(".places a[href='/app/keys'] #keys-stopped"),
        "1 stopped",
        "in the entry Keys, also on phones"
    );
    assert_eq!((page.attr("a.me", "href").as_deref(), page.text("a.me").as_str()), (Some("/app/account"), "R"));
    assert_eq!(page.count(".foot form[action='/logout']"), 1);
    assert_eq!(page.count(".banner"), 0);
    let rina = stage.sample.as_ref().unwrap().rina.user.0;
    // Low is said with one mark and a sentence, empty with the other one (PAR-006, PAR-007). A day costs about Rp 27.000.
    let zero = stage.zero().await.user.0;
    let mut empty = stage.agent_of("zero").await;
    for (balance, mark, says) in [
        (60_000, ".is-near", "About 2 days of credit left at this week’s pace."),
        (20_000, ".is-near", "Less than a day of credit left at this week’s pace."),
        (0, ".is-stop", "Your balance is empty. Requests are refused until you add credit."),
    ] {
        let (who, agent) = if balance == 0 { (zero, &mut empty) } else { (rina, &mut agent) };
        stage.db.sql(format!("UPDATE wallets SET balance = {balance}000000 WHERE user_id = {who}")).await;
        let page = agent.get("/app/test").await;
        assert_eq!((page.count(".banner .state"), page.text(&format!(".banner {mark}")).as_str()), (1, says));
    }
    let without = Plan { pages: own_pages, payments: false, ..Plan::default() }.open().await;
    without.customer("rina").await;
    let page = without.agent_of("rina").await.get("/app/test").await;
    assert!(page.text("a.credit").contains("Contact us to buy credit"), "{}", page.text("a.credit"));
}

#[tokio::test]
async fn a_form_without_its_token_from_elsewhere_or_twice_a_field_is_refused() {
    let stage = stage().await;
    stage.customer("rina").await;
    stage.customer("budi").await;
    let (mut agent, mut other) = (stage.agent_of("rina").await, stage.agent_of("budi").await);
    agent.get("/app/test").await;
    other.get("/app/test").await;
    let (good, foreign) = (token(&agent), token(&other));
    assert_eq!(agent.post("/app/test", &good).await.status, 303);
    for bad in ["", "name=a", "_csrf=x", &foreign, &format!("{good}&{good}"), &format!("{good}&name=a&name=b")] {
        assert_eq!(agent.post("/app/test", bad).await.status, 403, "{bad}");
    }
    let kind = ("content-type", "application/x-www-form-urlencoded".to_owned());
    for from in
        [vec![], vec![("origin", "https://evil.example".to_owned())], vec![("sec-fetch-site", "cross-site".to_owned())]]
    {
        let headers: Vec<_> = from.iter().cloned().chain([kind.clone()]).collect();
        assert_eq!(agent.ask(Method::POST, "/app/test", &headers, Some(&good)).await.status, 403, "{from:?}");
    }
    let long = format!("{good}&name={}", "a".repeat(70_000));
    assert_eq!(agent.post("/app/test", &long).await.status, 413);
}

/// 35-security.md 6: no page can be added that takes a form without the check.
#[tokio::test]
async fn security_6_every_address_that_takes_a_form_refuses_one_without_a_token() {
    let stage = Stage::open().await;
    stage.customer("rina").await;
    let (inside, outside) = (stage.agent_of("rina").await, stage.agent());
    let mut seen = 0;
    for (method, path) in blance_web::pages().list() {
        if *method != Method::POST {
            continue;
        }
        seen += 1;
        let path = path.split('/').map(|part| if part.starts_with('{') { "x" } else { part }).collect::<Vec<_>>();
        let path = path.join("/");
        let mut answers = Vec::new();
        for agent in [&inside, &outside] {
            for body in ["", "_csrf=wrong"] {
                answers.push(agent.clone().post(&path, body).await.status);
            }
        }
        assert!(answers.contains(&403) && answers.iter().all(|s| [403, 303].contains(s)), "{path}: {answers:?}");
    }
    assert!(seen >= 2);
}

#[tokio::test]
async fn a_message_is_shown_once_and_names_what_changed() {
    let stage = stage().await;
    stage.customer("rina").await;
    let mut agent = stage.agent_of("rina").await;
    agent.get("/app/test").await;
    let body = format!("{}&name=<b>Saved", token(&agent));
    let got = agent.post("/app/test", &body).await;
    assert!(!got.header("set-cookie").contains("Saved"), "the message is sealed");
    let page = agent.follow(got).await;
    assert_eq!(page.text(".flash[role=status]"), "<b>Saved by 22");
    assert_eq!(agent.get("/app/test").await.count(".flash"), 0);
}

#[tokio::test]
async fn a_password_inside_the_form_confirms_the_customer_and_the_session_goes_on_with_a_new_cookie() {
    let stage = stage().await;
    stage.customer("rina").await;
    let mut agent = stage.agent_of("rina").await;
    stage.db.clock.advance(Duration::from_secs(3_600));
    agent.get("/app/test").await;
    let form = token(&agent);
    assert_eq!(agent.post("/app/test", &form).await.leads_to(), "/app/test?password=0");
    let wrong = agent.post("/app/test", &format!("{form}&_proof=wrong")).await;
    assert_ne!(wrong.leads_to(), "/app/test?password=0", "a wrong password has a sentence of its own");
    let before = agent.cookies["__Host-session"].clone();
    let right = format!("{form}&_proof={}", PASSWORD.replace(' ', "+"));
    assert_eq!(agent.post("/app/test", &right).await.leads_to(), "/app/test");
    assert_ne!(agent.cookies["__Host-session"], before);
    assert_eq!(agent.get("/app/test").await.status, 200);
}

#[tokio::test]
async fn a_script_sends_its_token_in_a_header_and_limits_answer_when_to_try_again() {
    let stage = stage().await;
    stage.customer("rina").await;
    let mut agent = stage.agent_of("rina").await;
    let page = agent.get("/app/test").await;
    let csrf = page.attr("[name=_csrf]", "value").unwrap();
    let json = ("content-type", "application/json".to_owned());
    let (from, kind) = (("origin", stage.url.clone()), json);
    let good = [from.clone(), kind.clone(), ("x-csrf-token", csrf)];
    let mut answers = Vec::new();
    for headers in [&good[..2], &good, &good, &good] {
        let got = agent.ask(Method::POST, "/app/test/script", headers, Some("{}")).await;
        answers.push((got.status, got.header("retry-after").to_owned()));
    }
    let answers: Vec<_> = answers.iter().map(|(status, wait)| (*status, wait.as_str())).collect();
    assert_eq!(answers, [(403, ""), (303, ""), (303, ""), (429, "60")]);
}

#[tokio::test]
async fn forms_from_one_address_have_a_limit() {
    let stage = stage().await;
    let mut agent = stage.agent();
    for _ in 0..300 {
        assert_eq!(agent.post("/login", "").await.status, 403);
    }
    let got = agent.post("/login", "").await;
    assert_eq!((got.status, got.header("retry-after")), (429, "60"));
    agent.headers.push(("x-real-ip", "203.0.113.8".to_owned()));
    assert_eq!(agent.post("/login", "").await.status, 403);
}

#[tokio::test]
async fn a_page_behind_a_mail_takes_forms_with_and_without_a_session() {
    let stage = stage().await;
    stage.customer("rina").await;
    let mut agent = stage.agent();
    agent.get("/login").await;
    let form = agent.form("/login", &[]);
    assert_eq!(agent.post("/app/test/anybody", &form).await.status, 303);
    let page = agent.send("/login", &[("login", "rina"), ("password", PASSWORD)]).await;
    assert_eq!(page.status, 303);
    assert_eq!(agent.post("/app/test/anybody", "_csrf=x").await.status, 403);
}

#[tokio::test]
async fn whoever_misses_an_address_or_answers_gives_them_before_the_console() {
    let stage = stage().await;
    let old = stage.db.customer_with("lama", |new| (new.email, new.verified) = (None, false)).await;
    let half = stage.db.customer_with("half", |new| new.restricted_owner = None).await;
    for buyer in [&old, &half] {
        stage.give_password(buyer.user).await;
        let got = stage.agent_of(&buyer.customer.username).await.get("/app/test?a=b").await;
        assert_eq!(got.leads_to(), "/app/email?return_to=/app/test%3Fa%3Db");
    }
}

/// 50-web.md 0.11
#[tokio::test]
async fn pages_fit_every_size_in_both_themes_with_and_without_scripts() {
    let Some(browser) = Browser::start().await else { return };
    let stage = stage().await;
    stage.customer("rina").await;
    let inside = stage.page(&browser, Default::default(), Some("rina")).await;
    stage.walk(&inside, "/app/test", 200).await;
    let outside = stage.page(&browser, Default::default(), None).await;
    stage.walk(&outside, "/login?ended=1", 200).await;
}
