//! `/app/email`: what an imported customer, or one made by us, is asked before the console opens.

use std::time::Duration;

use super::mail;
use crate::stage::{PASSWORD, Plan, Stage};

#[tokio::test]
async fn an_imported_customer_gives_an_address_and_answers_and_lands_where_they_wanted_to_go() {
    let stage = Stage::open().await;
    let old = stage.db.customer_with("lama", |new| {
        (new.email, new.verified, new.country, new.restricted_owner) = (None, false, None, None);
    });
    stage.give_password(old.await.user).await;
    let mut agent = stage.agent_of("lama").await;
    let page = agent.get("/app/email?return_to=/authorize%3Fclient_id%3Da").await;
    assert_eq!(page.text("h1"), "Add your e\u{2011}mail address");
    assert_eq!(page.count("[name=_proof]"), 0, "signed in a moment ago");
    let got = agent.send("/app/email", &[("email", "lama")]).await;
    assert_eq!((got.status, got.error("email").is_empty()), (422, false));
    let got = agent.send("/app/email", &[("email", "lama@example.com")]).await;
    let page = agent.follow(got).await;
    assert_eq!(page.text("h1"), "Enter the code");
    assert_eq!(
        (page.text(".lead").as_str(), page.text(".mailbox").as_str()),
        ("Sending a 6-digit code.", "lama@example.com")
    );
    let code = mail(&stage, "lama@example.com").await.code(6).unwrap();
    let got = agent.send("/app/email/code", &[("code", "000000")]).await;
    assert_eq!(got.error("code"), "That code is wrong. 4 tries left.");
    let got = agent.send("/app/email/code", &[("code", &code)]).await;
    let page = agent.follow(got).await;
    assert_eq!(page.text("h1"), "Tell us who this account is for");
    assert!(page.words().contains("Your address is confirmed."));
    let got = agent.send("/app/email/answers", &[("account_kind", "company"), ("country", "")]).await;
    assert_eq!(got.status, 422);
    for field in ["country", "restricted_owner", "terms"] {
        assert!(!got.error(field).is_empty(), "{field}");
    }
    let fields = [("account_kind", "company"), ("restricted_owner", "no"), ("country", "ID"), ("terms", "yes")];
    let got = agent.send("/app/email/answers", &fields).await;
    let got = agent.get(got.leads_to()).await;
    assert_eq!(got.leads_to(), "/authorize?client_id=a", "back to where they wanted to go");
    assert_eq!(agent.get("/app/email").await.leads_to(), "/app");
}

#[tokio::test]
async fn an_older_session_asks_for_the_password_inside_the_same_form() {
    let stage = Stage::open().await;
    let old = stage.db.customer_with("lama", |new| (new.email, new.verified) = (None, false)).await;
    stage.give_password(old.user).await;
    let mut agent = stage.agent_of("lama").await;
    stage.db.clock.advance(Duration::from_secs(3_600));
    let page = agent.get("/app/email").await;
    assert_eq!(page.count("[name=_proof]"), 1);
    assert_eq!(page.attr("[autofocus]", "id").as_deref(), Some("email"), "the address comes first");
    let got = agent.send("/app/email", &[("email", "lama@example.com"), ("_proof", "wrong")]).await;
    assert_eq!((got.status, got.error("_proof")), (422, "That password is wrong.".to_owned()));
    assert_eq!(got.attr("#email", "value").as_deref(), Some("lama@example.com"));
    let got = agent.send("/app/email", &[("_proof", PASSWORD)]).await;
    assert_eq!(agent.follow(got).await.text("h1"), "Enter the code");
    let got = agent.send("/app/email", &[]).await;
    let page = agent.follow(got).await;
    assert!(page.words().contains("You can send a new code in"), "{}", page.words());
    assert_eq!(agent.get("/app/email?another").await.text("h1"), "Add your e\u{2011}mail address");
}

#[tokio::test]
async fn while_mail_is_off_nobody_is_kept_out_for_want_of_an_address() {
    let stage = Plan { mail: false, ..Plan::default() }.open().await;
    let old = stage.db.customer_with("lama", |new| (new.email, new.verified) = (None, false)).await;
    stage.give_password(old.user).await;
    stage.accept_terms(old.user).await;
    let mut agent = stage.agent_of("lama").await;
    assert_eq!(agent.get("/device").await.status, 200);
    assert_eq!(agent.get("/app/email").await.leads_to(), "/app");
}
