//! Guessing and locking out (accounts.md 16, threats 1 to 3 and 17).

use std::time::{Duration, Instant};

use blance_e2e::{PASSWORD, Stack, Visitor};
use blance_testkit::{authenticator_code, eventually};
use http::Method;

use crate::cast::{call, make_token};

async fn try_password(visitor: &mut Visitor, name: &str, password: &str) -> (u16, String) {
    visitor.get("/login").await;
    let got = visitor.send("/login", &[("login", name), ("password", password)]).await;
    (got.status, if got.status == 303 { got.header("location").to_owned() } else { got.words() })
}

/// The newest link of this kind, once so many have arrived.
async fn link_in_mail(stack: &Stack, address: &str, kind: &str, count: usize) -> String {
    eventually(Duration::from_secs(20), || async {
        let mails = stack.outside.mail.mails_to(address);
        let links: Vec<_> =
            mails.iter().flat_map(blance_testkit::Mail::links).filter(|link| link.contains(kind)).collect();
        links.get(count - 1).cloned()
    })
    .await
}

#[tokio::test]
async fn e03_strangers_who_guess_two_hundred_times_do_not_keep_the_owner_out() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let mut known = stack.visitor();
    known.sign_in(&rina).await;
    known.get("/app").await;
    known.send("/logout", &[]).await;
    let mut said = Vec::new();
    for number in 0..200 {
        // From forty networks, with the name of the account and with one that nobody has.
        let mut stranger = stack.visitor();
        stranger.headers.push(("x-test-ip", format!("198.51.100.{}", number % 40)));
        let name = if number % 2 == 0 { "rina" } else { "nobody" };
        let (status, words) = try_password(&mut stranger, name, &format!("guess number {number}")).await;
        assert!(status != 303 && status < 500, "{status}: {words}");
        said.push((name, status, words.replace(name, "NAME")));
    }
    // Both names get the same answers, also when they have to wait.
    let of = |name: &str| said.iter().filter(|(own, ..)| *own == name).map(|(_, s, w)| (*s, w)).collect::<Vec<_>>();
    assert_eq!(of("rina"), of("nobody"));
    assert!(said.iter().any(|(_, status, _)| *status == 429 || *status == 422));
    // The browser of the owner gets in at once; a new one of a stranger does not, even with the right password.
    assert_eq!(try_password(&mut known, "rina", PASSWORD).await.0, 303);
    let mut new = stack.visitor();
    new.headers.push(("x-test-ip", "192.0.2.200".to_owned()));
    assert_ne!(try_password(&mut new, "rina", PASSWORD).await.0, 303, "a stranger who guessed right would be in");
    // While all this goes on, the model API does not notice.
    let begin = Instant::now();
    let key = stack.db.key(&rina.buyer).await;
    let url = format!("{}/v1/models", stack.api);
    assert_eq!(crate::cast::call(http::Method::GET, &url, key.secret.expose(), None).await.status, 200);
    assert!(begin.elapsed() < Duration::from_secs(2));
}

#[tokio::test]
async fn e03_a_code_of_the_second_factor_lets_one_browser_in_and_a_reset_leaves_it_on() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let mut owner = stack.visitor();
    owner.sign_in(&rina).await;
    owner.get("/app/account/2fa").await;
    let got = owner.send("/app/account/2fa/start", &[]).await;
    let secret = owner.follow(got).await.text("#secret");
    let code = authenticator_code(&secret, stack.now());
    assert_eq!(owner.send("/app/account/2fa/finish", &[("code", &code)]).await.status, 200);

    stack.advance(Duration::from_secs(60)).await;
    let code = authenticator_code(&secret, stack.now());
    let mut browsers = Vec::new();
    for _ in 0..6 {
        let mut browser = stack.visitor();
        let (status, to) = try_password(&mut browser, "rina", PASSWORD).await;
        assert_eq!((status, to.as_str()), (303, "/login/code"));
        browser.get("/login/code").await;
        assert_eq!(browser.get("/app").await.status, 303, "the password alone opens nothing");
        browser.get("/login/code").await;
        browsers.push(browser);
    }
    let mut tasks = tokio::task::JoinSet::new();
    for mut browser in browsers {
        let code = code.clone();
        tasks.spawn(async move { browser.send("/login/code", &[("code", &code)]).await.status });
    }
    let all = tasks.join_all().await;
    assert_eq!(all.iter().filter(|status| **status == 303).count(), 1, "{all:?}");

    // Whoever reads the mailbox gets a new password and still no way in.
    let mut thief = stack.visitor();
    thief.get("/forgot").await;
    thief.send("/forgot", &[("email", &rina.buyer.email)]).await;
    let link = link_in_mail(&stack, &rina.buyer.email, "/reset?t=", 1).await;
    let got = thief.get(&link).await;
    thief.follow(got).await;
    let new = "sandi baru dari kotak surat";
    assert_eq!(thief.send("/reset", &[("password", new)]).await.leads_to(), "/login");
    assert_eq!(try_password(&mut thief, "rina", new).await, (303, "/login/code".to_owned()));
    assert_eq!(thief.get("/app").await.status, 303);
    assert_eq!(owner.get("/app").await.status, 303, "a reset ends every session");
    let mut again = stack.visitor();
    let got = again.get(&link).await;
    assert!(again.follow(got).await.words().contains("This link no longer works"));
}

#[tokio::test]
async fn e03_a_link_for_a_new_password_works_for_thirty_minutes() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let mut browser = stack.visitor();
    for (count, minutes, works) in [(1, 31, false), (2, 29, true)] {
        browser.get("/forgot").await;
        browser.send("/forgot", &[("email", &rina.buyer.email)]).await;
        let link = link_in_mail(&stack, &rina.buyer.email, "/reset?t=", count).await;
        stack.advance(Duration::from_secs(minutes * 60)).await;
        let got = browser.get(&link).await;
        let page = browser.follow(got).await;
        assert_eq!(page.count("form[action='/reset']") == 1, works, "after {minutes} minutes: {}", page.words());
        assert_eq!(page.words().contains("This link no longer works"), !works);
    }
    // A page that was open in time does not help either.
    stack.advance(Duration::from_secs(120)).await;
    let got = browser.send("/reset", &[("password", "sandi yang terlambat 4")]).await;
    let page = browser.follow(got).await;
    assert!(page.words().contains("This link no longer works"), "{}", page.words());
    assert_eq!(try_password(&mut browser, "rina", PASSWORD).await.0, 303, "the old password is still the right one");
}

#[tokio::test]
async fn e03_whoever_takes_the_address_of_an_account_loses_it_again_to_the_old_mailbox() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let old = rina.buyer.email.clone();
    let mut browser = stack.visitor();
    browser.sign_in(&rina).await;
    // Somebody sits down at the open browser, right after the sign-in, and takes the address over.
    let mut thief = browser.clone();
    let token = make_token(&mut thief, "mine now", "50.000").await;
    let me = format!("{}/api/v1/me", stack.site);
    assert_eq!(call(Method::GET, &me, &token, None).await.status, 200);
    thief.get("/app/account/email").await;
    let new = "thief@example.org";
    let got = thief.send("/app/account/email", &[("email", new)]).await;
    thief.follow(got).await;
    let code = stack.outside.mail.wait_for(new, 1).await.code(6).unwrap();
    let wrong = if code == "123456" { "654321" } else { "123456" };
    let form = "/app/account/email/code";
    assert_ne!(thief.send(form, &[("code", wrong)]).await.status, 303, "another code than the one in the mail");
    thief.get("/app/account/email").await;
    assert_eq!(thief.send(form, &[("code", &code)]).await.status, 303);
    // From now on the links go to the new address, and the old one gets the way back.
    let undo = link_in_mail(&stack, &old, "/email/undo?t=", 1).await;
    let mut other = stack.visitor();
    other.get("/forgot").await;
    other.send("/forgot", &[("email", new)]).await;
    let taken = link_in_mail(&stack, new, "/reset?t=", 1).await;

    // Six days later the owner reads the mail, on another computer.
    stack.advance(Duration::from_secs(6 * 24 * 3600)).await;
    assert_eq!(thief.get("/app/keys").await.status, 200, "until then the thief is in");
    assert_eq!(call(Method::GET, &me, &token, None).await.status, 200);
    let mut owner = stack.visitor();
    let got = owner.get(&undo).await;
    owner.follow(got).await;
    let got = owner.send("/email/undo", &[]).await;
    assert_eq!(got.leads_to(), "/reset");
    // From this moment on, before a new password is chosen, everything that the thief had is over: browser and token.
    assert_eq!(thief.get("/app/keys").await.status, 303);
    assert_eq!(call(Method::GET, &me, &token, None).await.status, 401);
    owner.follow(got).await;
    let own = "kopi tubruk tanpa ampas 5";
    assert_eq!(owner.send("/reset", &[("password", own)]).await.leads_to(), "/login");
    assert_eq!(try_password(&mut owner, "rina", own).await.0, 303);
    // Neither the old password nor the other mailbox leads in again.
    assert_ne!(try_password(&mut thief, "rina", PASSWORD).await.0, 303);
    let got = other.get(&taken).await;
    assert!(other.follow(got).await.words().contains("This link no longer works"));
    let sent = stack.outside.mail.mails_to(new).len();
    other.get("/forgot").await;
    other.send("/forgot", &[("email", new)]).await;
    // A mail to the right address, asked for later, arrives; none has come to the wrong one before it.
    other.get("/forgot").await;
    other.send("/forgot", &[("email", &old)]).await;
    link_in_mail(&stack, &old, "/reset?t=", 1).await;
    assert_eq!(stack.outside.mail.mails_to(new).len(), sent);
    // The way back works once.
    let got = stack.visitor().get(&undo).await;
    let page = stack.visitor().follow(got).await;
    assert_eq!(page.count("form[action='/email/undo']"), 0, "{}", page.words());
}
