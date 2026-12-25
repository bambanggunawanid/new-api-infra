//! `/signup`, `/signup/verify`, `/signup/resend`.

use blance_testkit::{SmtpStage, SmtpTrouble};
use serde_json::json;
use std::time::Duration;

use super::{form, mail, sign_up};
use crate::stage::{Plan, Stage};

#[tokio::test]
async fn e01_from_the_form_to_the_console_with_the_code_from_the_mail() {
    let stage = Stage::open().await;
    let mut agent = stage.agent();
    let page = agent.get("/signup").await;
    assert_eq!(page.attr("#country option[selected]", "value").as_deref(), Some("ID"), "the country of this browser");
    assert_eq!(page.attr("#password", "autocomplete").as_deref(), Some("new-password"));
    let page = sign_up(&mut agent, "budi", "Budi@Example.com").await;
    assert_eq!((page.status, page.path.as_str()), (200, "/signup/verify"));
    assert_eq!(page.text(".lead"), "Sending a 6-digit code.");
    assert_eq!(page.text(".mailbox"), "budi@example.com", "whole, so that a wrong letter is seen");
    assert_eq!(page.attr("meta[http-equiv=refresh]", "content").as_deref(), Some("3"));
    let mail = mail(&stage, "budi@example.com").await;
    let page = agent.get("/signup/verify").await;
    assert_eq!(page.text(".lead"), "We sent a 6-digit code. It works until 14:15\u{a0}WIB.");
    assert_eq!(page.count("meta[http-equiv=refresh]"), 0, "it stands still while somebody types");
    let got = agent.send("/signup/verify", &[("code", "000000")]).await;
    assert_eq!((got.status, got.error("code")), (422, "That code is wrong. 4 tries left.".to_owned()));
    let code = mail.code(6).unwrap();
    let got = agent.send("/signup/verify", &[("code", &format!("{} {}", &code[..3], &code[3..]))]).await;
    assert_eq!(got.leads_to(), "/app");
    assert!(agent.cookies.contains_key("__Host-session"), "PAR-024: signed in directly");
    let terms: String = stage.db.one("SELECT terms_version FROM users WHERE username = 'budi'").await;
    assert!(!terms.is_empty(), "PAR-025: the version is stored");
}

/// E03: nobody learns whether an address has an account.
#[tokio::test]
async fn e03_a_known_address_gets_the_same_pages_and_another_mail() {
    let stage = Stage::open().await;
    stage.customer("rina").await;
    let mut seen = Vec::new();
    for (name, email) in [("someone", "new@example.com"), ("another", "rina@example.com")] {
        let mut agent = stage.agent();
        let page = sign_up(&mut agent, name, email).await;
        let wrong = agent.send("/signup/verify", &[("code", "000000")]).await;
        seen.push((page.words().replace(email, "?"), wrong.status, wrong.error("code")));
        let mail = mail(&stage, email).await;
        assert_eq!(mail.code(6).is_some(), name == "someone");
    }
    assert_eq!(seen[0], seen[1]);
}

#[tokio::test]
async fn every_mistake_is_said_at_its_field_and_nothing_typed_is_lost_but_the_password() {
    let stage = Stage::open().await;
    stage.customer("rina").await;
    let mut agent = stage.agent();
    agent.get("/signup").await;
    let fields = [
        ("username", "b!"),
        ("email", "budi@example"),
        ("password", "short"),
        ("country", ""),
        ("account_kind", "company"),
    ];
    let got = agent.send("/signup", &fields).await;
    assert_eq!(got.status, 422);
    for (field, says) in [
        ("username", "Use 3 to 20 letters, digits, - or _."),
        ("email", "Enter a full e-mail address, such as name@example.com."),
        ("country", "Choose your country."),
        ("restricted_owner", "Answer this question."),
        ("terms", "Accept the terms to continue."),
    ] {
        assert_eq!(got.error(field), says, "{field}");
    }
    assert_eq!(got.attr("#email", "value").as_deref(), Some("budi@example"));
    assert_eq!(got.attr("#password", "value"), None);
    assert_eq!(got.attr("[autofocus]", "id").as_deref(), Some("username"), "the first wrong field has the focus");
    agent.get("/signup").await;
    let taken = agent.send("/signup", &form("rina", "budi@example.com")).await;
    assert_eq!(taken.error("username"), "That username is taken.", "PAR-023");
    let mut fields = form("budi", "budi@example.com");
    fields[2] = ("password", "short");
    let weak = agent.send("/signup", &fields).await;
    assert_eq!(weak.status, 422);
    assert!(!weak.error("password").is_empty());
}

#[tokio::test]
async fn a_person_is_not_asked_who_owns_them() {
    let stage = Stage::open().await;
    let mut agent = stage.agent();
    agent.get("/signup").await;
    let mut fields = form("budi", "budi@example.com");
    fields[4] = ("terms", "");
    let got = agent.send("/signup", &fields).await;
    assert_eq!((got.count("#restricted_owner-error"), got.count("#terms-error")), (0, 1));
}

#[tokio::test]
async fn par_026_a_closed_door_says_why_and_offers_to_write() {
    let closed = Stage::open().await;
    closed.set("signup.open", json!(false)).await;
    let page = closed.agent().get("/signup").await;
    assert_eq!((page.status, page.text("h1")), (200, "Sign-up is closed".to_owned()));
    assert!(page.words().contains("New accounts are created by our team at the moment."));
    assert_eq!(page.text("main a.button"), "Request an account");
    assert_eq!(page.attr("main a.button", "href").as_deref(), Some("mailto:help@example.com"));
    let without = Plan { mail: false, ..Plan::default() }.open().await;
    let page = without.agent().get("/signup").await;
    assert!(page.words().contains("We cannot send confirmation mail yet."));
    // The door closes while somebody fills in the form.
    let stage = Stage::open().await;
    let mut agent = stage.agent();
    agent.get("/signup").await;
    stage.set("signup.open", json!(false)).await;
    let got = agent.send("/signup", &form("budi", "budi@example.com")).await;
    assert_eq!(got.text("h1"), "Sign-up is closed");
}

#[tokio::test]
async fn the_word_sent_waits_for_the_mail_server() {
    let stage = Stage::open().await;
    stage.smtp.always(SmtpStage::Recipient, SmtpTrouble::Refuse(450, "later".to_owned()));
    let mut agent = stage.agent();
    sign_up(&mut agent, "budi", "budi@example.com").await;
    stage.settle().await;
    let page = agent.get("/signup/verify").await;
    assert_eq!(page.text(".lead"), "The mail has not gone out yet. We are still trying.");
    assert!(!page.words().contains("We sent"));
}

#[tokio::test]
async fn par_022_a_new_code_can_be_sent_after_a_minute() {
    let stage = Stage::open().await;
    let mut agent = stage.agent();
    let page = sign_up(&mut agent, "budi", "budi@example.com").await;
    assert!(page.words().contains("You can send a new code from 14:01\u{a0}WIB."), "{}", page.words());
    assert_eq!(page.count(".resend button[hidden]"), 1, "a button that would be refused is not offered");
    let got = agent.send("/signup/resend", &[]).await;
    let page = agent.follow(got).await;
    assert!(page.text(".auth-says").starts_with("You can send a new code in"), "{}", page.words());
    let first = mail(&stage, "budi@example.com").await.code(6).unwrap();
    stage.db.clock.advance(Duration::from_secs(58));
    agent.get("/signup/verify").await;
    let got = agent.send("/signup/resend", &[]).await;
    let page = agent.follow(got).await;
    assert!(page.text(".auth-says").starts_with("You can send a new code in"), "{}", page.words());
    stage.db.clock.advance(Duration::from_secs(3));
    let page = agent.get("/signup/verify").await;
    assert_eq!((page.count(".resend button"), page.count(".resend button[hidden]")), (1, 0));
    let got = agent.send("/signup/resend", &[]).await;
    agent.follow(got).await;
    let second = mail(&stage, "budi@example.com").await.code(6).unwrap();
    assert_ne!(first, second);
    agent.get("/signup/verify").await;
    assert_eq!(agent.send("/signup/verify", &[("code", &second)]).await.leads_to(), "/app");
    let got = stage.agent().get("/signup/verify").await;
    assert_eq!(got.leads_to(), "/signup", "another browser has nothing to finish");
}

#[tokio::test]
async fn a_name_that_was_taken_in_the_meantime_is_asked_again_and_the_code_stays() {
    let stage = Stage::open().await;
    let mut agent = stage.agent();
    sign_up(&mut agent, "budi", "budi@example.com").await;
    let code = mail(&stage, "budi@example.com").await.code(6).unwrap();
    stage.db.customer_with("budi", |new| new.email = None).await;
    let got = agent.send("/signup/verify", &[("code", &code)]).await;
    assert_eq!((got.status, got.text("h1")), (422, "budi is taken".to_owned()));
    assert_eq!(got.text(".lead"), "Your code is right. Choose another username to finish.");
    assert_eq!(got.attr("#username", "value").as_deref(), Some("budi"), "a letter more may be enough");
    assert_eq!(got.count("#username-error"), 0, "the headline has said it");
    assert_eq!(got.attr("[name=code]", "value"), Some(code));
    let got = agent.send("/signup/verify", &[("username", "x")]).await;
    assert_eq!(got.error("username"), "Use 3 to 20 letters, digits, - or _.");
    assert_eq!(agent.send("/signup/verify", &[("username", "budi2")]).await.leads_to(), "/app");
}

#[tokio::test]
async fn par_030_with_the_bot_check_on_a_form_without_it_is_refused_and_only_there_the_policy_opens() {
    let stage = Plan { turnstile: true, ..Plan::default() }.open().await;
    let mut agent = stage.agent();
    let page = agent.get("/signup").await;
    assert!(page.header("content-security-policy").contains("script-src 'self' https://challenges.cloudflare.com"));
    assert_eq!(page.attr(".cf-turnstile", "data-sitekey").as_deref(), Some(stage.turnstile.site_key()));
    let got = agent.send("/signup", &form("budi", "budi@example.com")).await;
    assert_eq!(got.error("check"), "The check did not finish. Try again.");
    let token = stage.turnstile.token("signup");
    let fields = [&form("budi", "budi@example.com")[..], &[("cf-turnstile-response", token.as_str())]].concat();
    let got = agent.send("/signup", &fields).await;
    assert_eq!(got.leads_to(), "/signup/verify");
    assert!(!agent.follow(got).await.header("content-security-policy").contains("cloudflare"));
}

/// A code that cannot work any more is never asked for, before and after a reload. What helps is the only button.
#[tokio::test]
async fn a_dead_code_has_no_field_and_the_repair_is_the_button() {
    let stage = Stage::open().await;
    let mut agent = stage.agent();
    sign_up(&mut agent, "budi", "budi@example.com").await;
    stage.settle().await;
    agent.get("/signup/verify").await;
    let mut got = agent.send("/signup/verify", &[("code", "000000")]).await;
    for _ in 0..4 {
        got = agent.send("/signup/verify", &[("code", "000000")]).await;
    }
    for page in [got, agent.get("/signup/verify").await] {
        assert_eq!(page.text("h1"), "This code no longer works");
        assert_eq!((page.count("#code"), page.count("main button")), (0, 0), "{}", page.words());
        assert!(page.words().contains("You can send a new code from 14:01\u{a0}WIB."), "{}", page.words());
        assert!(!page.words().contains("It works until") && !page.words().contains("spam"));
        assert_eq!(page.attr("meta[http-equiv=refresh]", "content").as_deref(), Some("61"), "then the button is there");
    }
    stage.db.clock.advance(Duration::from_secs(61));
    let page = agent.get("/signup/verify").await;
    assert_eq!((page.text("main button.is-wide").as_str(), page.count("main button")), ("Send a new code", 1));
    let got = agent.send("/signup/resend", &[]).await;
    assert_eq!(agent.follow(got).await.count("#code"), 1);
    stage.db.clock.advance(Duration::from_secs(16 * 60));
    let page = agent.get("/signup/verify").await;
    assert_eq!((page.text("h1").as_str(), page.count("#code")), ("This code is too old", 0));
    assert_eq!(page.text("main button.is-wide"), "Send a new code");

    let stage = Stage::open().await;
    stage.smtp.always(SmtpStage::Recipient, SmtpTrouble::Refuse(550, "no".to_owned()));
    let mut agent = stage.agent();
    sign_up(&mut agent, "budi", "budi@example.com").await;
    stage.settle().await;
    let page = agent.get("/signup/verify").await;
    assert_eq!((page.text("h1").as_str(), page.count("#code")), ("This address takes no mail", 0));
    assert_eq!(page.text("main a.button"), "Use another address");
}

#[tokio::test]
async fn one_wrong_letter_in_the_address_costs_the_password_and_the_tick_only() {
    let stage = Stage::open().await;
    let mut agent = stage.agent();
    sign_up(&mut agent, "budi", "bdui@example.com").await;
    let page = agent.get("/signup").await;
    let value = |selector: &str| page.attr(selector, "value");
    assert_eq!((value("#username").as_deref(), value("#email").as_deref()), (Some("budi"), Some("bdui@example.com")));
    assert_eq!(value("#country option[selected]").as_deref(), Some("ID"));
    assert_eq!(value("[name=account_kind][checked]").as_deref(), Some("person"));
    assert_eq!(page.attr("[autofocus]", "id").as_deref(), Some("email"));
    assert_eq!((page.attr("#password", "value"), page.count("[name=terms][checked]")), (None, 0));
    let fields = [("email", "budi@example.com"), ("password", "nasi goreng tanpa kecap"), ("terms", "yes")];
    let got = agent.send("/signup", &fields).await;
    let page = agent.follow(got).await;
    assert_eq!(page.text(".mailbox"), "budi@example.com");
    let code = mail(&stage, "budi@example.com").await.code(6).unwrap();
    assert_eq!(agent.send("/signup/verify", &[("code", &code)]).await.leads_to(), "/app");
    let fresh = stage.agent().get("/signup").await;
    assert_eq!(fresh.attr("#email", "value").as_deref(), Some(""), "another browser learns nothing");
}

/// Somebody whom some models refuse learns it before the account exists, and long before a payment.
#[tokio::test]
async fn answers_that_close_models_are_answered_at_once() {
    let stage = Stage::open().await;
    let near = stage.db.provider_with("Near", |new| new.countries = vec!["ID".to_owned()]).await;
    let all = stage.db.provider("All", "https://all.example", "sk-x").await;
    stage.db.model("near", near).await;
    stage.db.model("all", all).await;
    let says = "Because of your answers you can use 1 of our 2 models.";
    for (name, kind, country, owner, is_told) in [
        ("citra", "person", "CN", "", true),
        ("dewi", "company", "ID", "yes", true),
        ("budi", "person", "ID", "", false),
    ] {
        let mut agent = stage.agent();
        agent.get("/signup").await;
        let email = format!("{name}@example.com");
        let mut fields = form(name, &email).to_vec();
        fields.retain(|(field, _)| *field != "account_kind");
        fields.extend([("account_kind", kind), ("country", country), ("restricted_owner", owner)]);
        let got = agent.send("/signup", &fields).await;
        let page = agent.follow(got).await;
        assert_eq!(page.words().contains(says), is_told, "{name}: {}", page.words());
        let code = mail(&stage, &email).await.code(6).unwrap();
        let got = agent.send("/signup/verify", &[("code", &code)]).await;
        assert_eq!(got.leads_to(), "/app");
        assert_eq!(agent.cookies.contains_key("__Host-flash"), is_told, "the first page of the console says it again");
    }
}
