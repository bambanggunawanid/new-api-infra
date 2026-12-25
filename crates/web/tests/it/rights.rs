//! Who may do what: other customers, other sites, old confirmations, forged claims.

use std::time::Duration;

use axum::http::Method;
use blance_common::Network;
use blance_shapes::LinkClaim;
use blance_testkit::authenticator_code;

use crate::auth::programs::{authorize, signed_in};
use crate::stage::{Agent, PASSWORD, Stage};

const LATER: Duration = Duration::from_secs(16 * 60);

fn csrf(agent: &Agent) -> String {
    let form = agent.form("/logout", &[]);
    form.split('&').find(|p| p.starts_with("_csrf=")).unwrap().to_owned()
}

/// Two customers, `budi` and `tono`, both signed in.
async fn two() -> (Stage, Agent, Agent) {
    let stage = Stage::open().await;
    stage.customer("budi").await;
    stage.customer("tono").await;
    let budi = stage.agent_of("budi").await;
    let mut tono = stage.agent_of("tono").await;
    tono.get("/app/account").await;
    (stage, budi, tono)
}

fn claim(code: &str, who: i64, name: &str) -> LinkClaim {
    let (code, name) = (code.to_owned(), name.to_owned());
    LinkClaim { code, telegram_user_id: who, name, username: None, language: "en".to_owned() }
}

async fn offer(agent: &mut Agent) -> String {
    agent.get("/app/account/telegram").await;
    let page = agent.send("/app/account/telegram", &[("cap", "25000")]).await;
    page.attr(".steps a", "href").unwrap_or_else(|| panic!("{}", page.words())).rsplit('=').next().unwrap().to_owned()
}

/// E30. The answer is the same as for something that never was.
#[tokio::test]
async fn nothing_of_somebody_else_can_be_seen_or_ended() {
    let (stage, mut budi, mut tono) = two().await;
    stage.accounts.remember_bot("example_bot".to_owned()).await.unwrap();
    let mut second = stage.agent_of("budi").await;
    signed_in(&stage, &mut budi, "budi-laptop").await;
    budi.get(&authorize("waiting")).await;
    budi.send("/authorize", &[("answer", "allow")]).await;
    budi.get("/app/account/tokens").await;
    let body = budi.form("/app/account/tokens", &[("name", "nightly")]) + "&scopes=keys%3Awrite";
    let token = budi.post("/app/account/tokens", &body).await.text("#token");
    budi.get("/app/money").await;
    let order = budi.send("/app/money", &[("amount", "100000"), ("method", "QRIS")]).await.leads_to().to_owned();
    let code = offer(&mut budi).await;
    let page = budi.get("/app/account/telegram").await;
    let offered = page.attr("form[action$='/refuse']", "action").unwrap();
    let sessions = budi.get("/app/account/sessions").await;
    let end = sessions.attr(".session form", "action").unwrap();
    let devices = budi.get("/app/account/devices").await;
    let device = devices.attr("a[href$='/remove']", "href").unwrap();
    let deny = devices.attr("form[action$='/deny']", "action").unwrap();
    let tokens = budi.get("/app/account/tokens").await.attr("a[href$='/remove']", "href").unwrap();
    let mut gets = vec![order.clone(), device.clone(), tokens.clone()];
    let mut posts = vec![
        format!("{order}/cancel"),
        device.clone(),
        device.replace("/remove", "/stop"),
        deny,
        tokens.clone(),
        tokens.replace("/remove", "/stop"),
        end,
        offered,
    ];
    let snapshot = {
        "SELECT (SELECT group_concat(state) FROM orders) || '|' || (SELECT group_concat(state) FROM telegram_links) || '|' ||
             (SELECT group_concat(state) FROM api_keys) || '|' || (SELECT count(*) FROM sessions WHERE ended_at IS NULL) || '|' ||
             (SELECT count(*) FROM devices WHERE ended_at IS NULL)"
    };
    let body = csrf(&tono);
    for round in 0..3 {
        let before = stage.db.one::<String>(snapshot).await;
        for path in &gets {
            assert_eq!(tono.get(path).await.status, 404, "{path}");
        }
        for path in &posts {
            let got = tono.post(path, &body).await;
            assert_eq!(got.status, 404, "round {round}: {path}");
        }
        assert_eq!(stage.db.one::<String>(snapshot).await, before);
        let words = tono.get("/app/account/telegram").await.words() + &tono.get("/app/account/sessions").await.words();
        assert!(!words.contains("Budi K"), "{words}");
        if round == 0 {
            stage.accounts.claim_telegram(claim(&code, 77, "Budi K")).await.unwrap();
            let page = budi.get("/app/account/telegram").await;
            posts = vec![
                page.attr("form[action$='/allow']", "action").unwrap(),
                page.attr("form[action$='/refuse']", "action").unwrap(),
            ];
            gets = vec![];
        } else if round == 1 {
            let allow = posts[0].clone();
            let got = budi.send(&allow, &[]).await;
            assert_eq!(got.status, 303);
            let page = budi.get("/app/account/telegram").await;
            let remove = page.attr("a[href$='/remove']", "href").unwrap();
            gets = vec![remove.clone()];
            posts = vec![remove, allow];
        }
    }
    assert_eq!(second.get("/app/account").await.status, 200);
    assert!(stage.accounts.token(&token, blance_shapes::Scope::KeysWrite, &Network::local()).await.is_ok());
}

/// Two tabs: what was answered in one of them is told in the other, and is no error.
#[tokio::test]
async fn what_this_account_has_ended_already_is_told_in_words() {
    let (stage, mut budi, _) = two().await;
    stage.accounts.remember_bot("example_bot".to_owned()).await.unwrap();
    let mut second = stage.agent_of("budi").await;
    let page = budi.get("/app/account/sessions").await;
    let end = page.attr(".session form", "action").unwrap();
    let body = csrf(&budi);
    assert_eq!(budi.post(&end, &body).await.status, 303);
    assert_eq!(second.get("/app/account").await.leads_to(), "/login?ended=1&return_to=/app/account");
    let got = budi.post(&end, &body).await;
    assert_eq!(budi.follow(got).await.text(".flash"), "That browser was signed out already.");
    offer(&mut budi).await;
    let refuse = budi.get("/app/account/telegram").await.attr("form[action$='/refuse']", "action").unwrap();
    for _ in 0..2 {
        let got = budi.post(&refuse, &body).await;
        assert_eq!(budi.follow(got).await.text(".flash"), "Nothing was connected.");
    }
    let got = budi.post(&refuse.replace("/refuse", "/allow"), &body).await;
    assert!(budi.follow(got).await.text(".flash").starts_with("That was too late."));
    budi.get(&authorize("waiting")).await;
    budi.send("/authorize", &[("answer", "allow")]).await;
    let deny = budi.get("/app/account/devices").await.attr("form[action$='/deny']", "action").unwrap();
    for says in ["The program cannot sign in any more.", "That program is not waiting any more."] {
        let got = budi.post(&deny, &body).await;
        assert_eq!(budi.follow(got).await.text(".flash"), says);
    }
}

/// Every POST of the crate: without the token, from another site, without a session.
#[tokio::test]
async fn every_form_wants_token_source_and_session() {
    let (stage, mut budi, _) = two().await;
    budi.get("/app/account").await;
    let good = csrf(&budi);
    let list = blance_web::pages();
    let kind = ("content-type", "application/x-www-form-urlencoded".to_owned());
    let own = ("origin", stage.url.clone());
    let same = ("sec-fetch-site", "same-origin".to_owned());
    let mut odd = Vec::new();
    for (method, path) in list.list().iter().filter(|(m, p)| *m == Method::POST && p.starts_with("/app/")) {
        let path = path.replace("{order}", "TU-20261223-222222").replace("{id}", "x");
        let tries = [
            ("no token", vec![kind.clone(), own.clone(), same.clone()], String::new()),
            ("other origin", vec![kind.clone(), ("origin", "https://evil.example".into())], good.clone()),
            ("no origin", vec![kind.clone()], good.clone()),
            ("cross-site", vec![kind.clone(), own.clone(), ("sec-fetch-site", "cross-site".into())], good.clone()),
        ];
        for (what, headers, body) in tries {
            let got = budi.ask(method.clone(), &path, &headers, Some(&body)).await;
            if got.status != 403 {
                odd.push(format!("{path} {what}: {}", got.status));
            }
        }
        let mut nobody = stage.agent();
        let got = nobody.ask(method.clone(), &path, &[kind.clone(), own.clone(), same.clone()], Some(&good)).await;
        if got.status != 303 || !got.header("location").starts_with("/login") {
            odd.push(format!("{path} nobody: {} {}", got.status, got.header("location")));
        }
    }
    assert!(odd.is_empty(), "{odd:#?}");
}

/// 35-security.md 6 and the fifteen minutes of the account pages.
#[tokio::test]
async fn every_change_of_who_can_get_in_wants_a_young_confirmation() {
    let (stage, mut budi, _) = two().await;
    stage.accounts.remember_bot("example_bot".to_owned()).await.unwrap();
    let state = {
        "SELECT group_concat(state) || (SELECT count(*) FROM totp) || (SELECT count(*) FROM personal_tokens) ||
             (SELECT count(*) FROM telegram_links) || hex(max(password_enc)) FROM users"
    };
    stage.db.later(LATER);
    let before = stage.db.one::<String>(state).await;
    for proof in ["", "wrong wrong wrong"] {
        for (page, action, fields) in [
            ("/app/account/email", "/app/account/email", vec![("email", "new@example.com")]),
            ("/app/account/password", "/app/account/password", vec![("password", "rendang padang siang hari")]),
            ("/app/account/2fa", "/app/account/2fa/start", vec![]),
            ("/app/account/tokens", "/app/account/tokens", vec![("name", "t")]),
            ("/app/account/telegram", "/app/account/telegram", vec![("cap", "25000")]),
            ("/app/account/close", "/app/account/close", vec![]),
        ] {
            budi.get(page).await;
            let mut fields = fields;
            fields.push(("_proof", proof));
            let got = budi.send(action, &fields).await;
            assert_eq!(got.status, 422, "{action} {proof:?}");
            assert_eq!(got.count("#_proof"), 1, "{action}");
            assert_eq!(!got.error("_proof").is_empty(), !proof.is_empty(), "{action} {:?}", got.error("_proof"));
            got.keeps_the_rules();
        }
    }
    let body = csrf(&budi);
    for path in
        ["/app/account/2fa/finish", "/app/account/2fa/codes", "/app/account/2fa/stop", "/app/account/email/code"]
    {
        let got = budi.post(path, &body).await;
        assert!(got.status == 422 || got.leads_to().starts_with("/app/account/"), "{path}");
    }
    assert_eq!(stage.db.one::<String>(state).await, before);
    assert_eq!(budi.get("/app/account/export.zip").await.leads_to(), "/confirm?next=/app/account/export");
}

/// A second factor that was begun and left.
#[tokio::test]
async fn a_second_factor_left_half_way_changes_nothing_and_can_be_begun_again() {
    let (stage, mut budi, _) = two().await;
    budi.get("/app/account/2fa").await;
    budi.send("/app/account/2fa/start", &[]).await;
    let mut tab = budi.clone();
    let first = budi.get("/app/account/2fa").await.text("#secret");
    assert!(stage.agent_of("budi").await.get("/app/account").await.words().contains("Off"));
    // A new browser signs in with the password alone.
    let mut other = stage.agent();
    other.get("/login").await;
    let got = other.send("/login", &[("login", "budi"), ("password", PASSWORD)]).await;
    assert!(!got.header("location").contains("code"));
    // The second tab was opened before and begins again: which secret counts now?
    let body = csrf(&tab);
    let again = tab.post("/app/account/2fa/start", &body).await;
    let page = tab.follow(again).await;
    let second = page.text("#secret");
    let code = authenticator_code(&first, stage.db.store.now());
    let got = budi.send("/app/account/2fa/finish", &[("code", &code)]).await;
    assert_eq!(got.status, 422, "the first secret was replaced by the second one");
    assert_eq!(got.text("#secret"), second);
    // An hour later, with the confirmation gone.
    stage.db.later(Duration::from_secs(3_600));
    let page = tab.get("/app/account/2fa").await;
    page.keeps_the_rules();
    assert_eq!(page.count("#secret"), 0, "the secret is shown only after a young confirmation");
    let got = tab.send("/app/account/2fa/start", &[("_proof", PASSWORD)]).await;
    let page = tab.follow(got).await;
    let third = page.text("#secret");
    let code = authenticator_code(&third, stage.db.store.now());
    let got = tab.send("/app/account/2fa/finish", &[("code", &code)]).await;
    assert_eq!(got.count(".recovery li"), 10, "{}", got.words());
    let count: i64 = stage.db.one("SELECT count(*) FROM totp").await;
    assert_eq!(count, 1);
}

#[tokio::test]
async fn telegram_allow_on_claims_that_are_forged_old_or_answered() {
    let (stage, mut budi, mut tono) = two().await;
    stage.accounts.remember_bot("example_bot".to_owned()).await.unwrap();
    assert!(stage.accounts.claim_telegram(claim("0123456789012345678901", 66, "Mallory")).await.is_err());
    let code = offer(&mut budi).await;
    let hostile = "</title><form action=/logout><script>alert(1)</script>\u{202e}\u{200b}\nBudi (@budi)";
    stage.accounts.claim_telegram(claim(&code, 66, hostile)).await.unwrap();
    assert!(stage.accounts.claim_telegram(claim(&code, 77, "Budi")).await.is_err(), "a link works once");
    let page = budi.get("/app/account/telegram").await;
    page.keeps_the_rules();
    assert!(!page.body.contains("<script>alert"));
    let allow = page.attr("form[action$='/allow']", "action").unwrap();
    // The page was open too long: the claim is over.
    stage.db.later(Duration::from_secs(11 * 60));
    let got = budi.send(&allow, &[]).await;
    assert!(budi.follow(got).await.text(".flash").starts_with("That was too late."));
    assert_eq!(stage.db.one::<i64>("SELECT count(*) FROM api_keys").await, 0);
    // Confirmed again, a new one. Two clicks on Allow make one key.
    let mut budi = stage.agent_of("budi").await;
    let code = offer(&mut budi).await;
    stage.accounts.claim_telegram(claim(&code, 66, "Budi (@budi)")).await.unwrap();
    let page = budi.get("/app/account/telegram").await;
    let allow = page.attr("form[action$='/allow']", "action").unwrap();
    let form = budi.form(&allow, &[]);
    let (mut a, mut b) = (budi.clone(), budi.clone());
    let (one, two) = tokio::join!(a.post(&allow, &form), b.post(&allow, &form));
    assert_eq!((one.status, two.status), (303, 303));
    assert_eq!(stage.db.one::<i64>("SELECT count(*) FROM api_keys").await, 1);
    // The same Telegram account linked by somebody else.
    let code = offer(&mut tono).await;
    stage.accounts.claim_telegram(claim(&code, 66, "Budi (@budi)")).await.unwrap();
    let page = tono.get("/app/account/telegram").await;
    let allow = page.attr("form[action$='/allow']", "action").unwrap();
    tono.send(&allow, &[]).await;
    assert_eq!(stage.db.one::<i64>("SELECT count(*) FROM telegram_links WHERE state = 'linked'").await, 1);
    let page = budi.get("/app/account/telegram").await;
    assert_eq!(page.text("h1"), "Telegram is not connected. Ask for your balance and get notices there.");
}

/// A first name can hold "(@budi_k)" and blank letters that push the rest out of sight. The real user name stands
/// apart from it.
#[tokio::test]
async fn a_claim_cannot_pretend_to_be_another_telegram_user() {
    let (stage, mut budi, _) = two().await;
    stage.accounts.remember_bot("example_bot".to_owned()).await.unwrap();
    for (username, shown) in [(Some("mallory"), "@mallory"), (None, "none")] {
        let code = offer(&mut budi).await;
        let name = format!("Budi (@budi_k){}", "\u{2800}".repeat(50));
        let claim = LinkClaim { username: username.map(str::to_owned), ..claim(&code, 66, &name) };
        stage.accounts.claim_telegram(claim).await.unwrap();
        let page = budi.get("/app/account/telegram").await;
        page.keeps_the_rules();
        assert_eq!(page.text("h1"), "“Budi (@budi_k)” wants to connect. Is that you?");
        assert_eq!(page.text(".facts div:nth-child(2) dd"), shown);
        let refuse = page.attr("form[action$='/refuse']", "action").unwrap();
        budi.send(&refuse, &[]).await;
    }
}

/// Whether an address belongs to somebody is never told.
#[tokio::test]
async fn a_new_address_that_is_taken_gets_the_same_answer() {
    let (stage, mut budi, mut tono) = two().await;
    budi.get("/app/account/email").await;
    let one = budi.send("/app/account/email", &[("email", "tono@example.com")]).await;
    tono.get("/app/account/email").await;
    let two = tono.send("/app/account/email", &[("email", "free@example.com")]).await;
    assert_eq!((one.status, one.header("location")), (two.status, two.header("location")));
    stage.settle().await;
    let (a, b) = (budi.get("/app/account/email").await.text("main"), tono.get("/app/account/email").await.text("main"));
    assert_eq!(
        a.replace("tono@example.com", "X").replace("budi@", "me@"),
        b.replace("free@example.com", "X").replace("tono@", "me@")
    );
}
