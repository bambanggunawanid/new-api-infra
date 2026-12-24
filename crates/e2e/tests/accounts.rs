//! E03: the ways into an account that the attacks in `tests/security` leave out: an address that is known already, codes that
//! were used, and a second factor that support takes away.
#![allow(clippy::unwrap_used, clippy::expect_used, reason = "a test ends with the reason")]

use std::time::Duration;

use blance_e2e::{PASSWORD, PATIENCE, Stack};
use blance_testkit::{authenticator_code, eventually};

const HOUR: Duration = Duration::from_secs(3_600);

#[tokio::test]
async fn e03_whoever_signs_up_with_a_known_address_learns_nothing_and_its_owner_gets_a_mail() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let (mut stranger, mut new) = (stack.visitor(), stack.visitor());
    let known = stranger.ask_for_an_account("somebody", &rina.buyer.email, PASSWORD).await;
    let unknown = new.ask_for_an_account("anybody", "anybody@example.com", PASSWORD).await;
    assert_eq!((known.status, known.leads_to()), (unknown.status, unknown.leads_to()));
    let code = stack.outside.mail.wait_for("anybody@example.com", 1).await.code(6).unwrap();
    let mail = stack.outside.mail.wait_for(&rina.buyer.email, 1).await;
    assert!(mail.code(6).is_none(), "no code for an address that has an account: {}", mail.text());
    // When its mail is out, each sees the same page, word for word but for the address.
    let sent = async |visitor: &blance_e2e::Visitor, address: &str| {
        let look = || {
            let mut visitor = visitor.clone();
            async move {
                Some(visitor.get("/signup/verify").await.words())
                    .filter(|words| words.contains("We sent a 6-digit code"))
            }
        };
        eventually(PATIENCE, look).await.replace(address, "").replace(char::is_whitespace, "")
    };
    assert_eq!(sent(&stranger, &rina.buyer.email).await, sent(&new, "anybody@example.com").await);
    stranger.get("/signup/verify").await;
    new.get("/signup/verify").await;
    // The code of somebody else opens nothing here, and is still good where it belongs. Then it is used up.
    let wrong = stranger.send("/signup/verify", &[("code", &code)]).await;
    assert_eq!((wrong.status, wrong.count("#code-error")), (422, 1), "{}", wrong.words());
    let replay = new.clone();
    assert_eq!(new.send("/signup/verify", &[("code", &code)]).await.leads_to(), "/app");
    let mut replay = replay;
    let again = replay.send("/signup/verify", &[("code", &code)]).await;
    assert!(again.status != 303 || again.header("location") != "/app", "a code that was used: {}", again.words());
    let names = "SELECT group_concat(username) FROM (SELECT username FROM users ORDER BY id)";
    assert_eq!(stack.db.one::<String>(names).await, "rina,anybody");
}

#[tokio::test]
async fn e03_support_takes_a_lost_second_factor_away_after_three_days_unless_its_owner_says_no() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let mut visitor = stack.visitor();
    visitor.sign_in(&rina).await;
    let (secret, _) = visitor.add_second_factor(stack.now()).await;
    let path = format!("/customers/{}/second-factor", rina.buyer.id);
    let factor = "SELECT count(*) FROM totp WHERE subject = 'user'";
    let mut ayu = stack.desk("ayu").await;
    ayu.act(&path, &[("note", "asked by phone")]).await;

    // The owner of the mailbox says no, and it stays.
    let mut other = stack.visitor();
    let link = stack.link_in_mail(&rina.buyer.email, "/login/keep-codes", 1).await;
    let got = other.get(&link).await;
    other.follow(got).await;
    assert!(other.send("/login/keep-codes", &[]).await.status < 400);
    stack.advance(73 * HOUR).await;
    assert_eq!(stack.db.one::<i64>("SELECT count(*) FROM totp WHERE reset_after IS NOT NULL").await, 0);
    let mut back = stack.visitor();
    back.get("/login").await;
    assert_eq!(back.send("/login", &[("login", "rina"), ("password", PASSWORD)]).await.leads_to(), "/login/code");
    back.get("/login/code").await;
    let code = authenticator_code(&secret, stack.now());
    assert_eq!(back.send("/login/code", &[("code", &code)]).await.leads_to(), "/app");

    // Nobody says anything: a second mail after two days, and after three the password alone is enough.
    ayu.sign_in().await;
    ayu.act(&path, &[("note", "asked by phone again")]).await;
    let mails = || {
        stack
            .outside
            .mail
            .mails_to(&rina.buyer.email)
            .iter()
            .filter(|m| m.links().iter().any(|l| l.contains("keep-codes")))
            .count()
    };
    eventually(PATIENCE, || async { mails() == 2 }).await;
    stack.advance(49 * HOUR).await;
    eventually(PATIENCE, || async { mails() == 3 }).await;
    let mut early = stack.visitor();
    early.get("/login").await;
    assert_eq!(early.send("/login", &[("login", "rina"), ("password", PASSWORD)]).await.leads_to(), "/login/code");
    stack.advance(24 * HOUR).await;
    let mut late = stack.visitor();
    late.get("/login").await;
    assert_eq!(late.send("/login", &[("login", "rina"), ("password", PASSWORD)]).await.leads_to(), "/app");
    eventually(PATIENCE, || async { stack.db.one::<i64>(factor).await == 0 }).await;
}
