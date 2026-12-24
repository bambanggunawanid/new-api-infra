//! Walls that hold for every page before the console: headers, cookies, redirects, what a page says about accounts, the bot
//! check, and what another website can do in a real browser.

use axum::Router;
use axum::http::Method;
use axum::response::Html;
use axum::routing::get;
use blance_accounts::people::return_to;
use blance_testkit::{Browser, Look};
use futures_util::StreamExt as _;

use super::programs::authorize;
use crate::stage::{Got, PASSWORD, Plan, Stage};

const NEW: &str = "bakso kuah tanpa micin";
const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";

fn check(got: &Got, at: &str) -> Vec<String> {
    let mut bad = Vec::new();
    let policy = got.header("content-security-policy");
    for part in ["default-src 'none'", "frame-ancestors 'none'", "base-uri 'none'", "form-action 'self'"] {
        if !policy.contains(part) {
            bad.push(format!("{at}: no {part}"));
        }
    }
    if policy.contains("unsafe") || policy.contains('*') && !at.contains("/authorize") {
        bad.push(format!("{at}: open policy {policy}"));
    }
    for (name, value) in [
        ("x-frame-options", "DENY"),
        ("cache-control", "no-store"),
        ("x-robots-tag", "noindex"),
        ("x-content-type-options", "nosniff"),
    ] {
        if got.header(name) != value {
            bad.push(format!("{at}: {name} is {:?}", got.header(name)));
        }
    }
    if got.header("referrer-policy") != "same-origin" {
        bad.push(format!("{at}: referrer-policy {}", got.header("referrer-policy")));
    }
    for cookie in got.headers.get_all("set-cookie") {
        let c = cookie.to_str().unwrap();
        if !(c.contains("; Path=/") && c.contains("; Secure") && c.contains("; HttpOnly") && c.contains("SameSite=Lax"))
            || c.contains("Domain")
        {
            bad.push(format!("{at}: cookie {c}"));
        }
    }
    bad
}

/// PAR-318, PAR-319
#[tokio::test]
async fn every_answer_has_its_headers() {
    let stage = Stage::open().await;
    stage.customer("rina").await;
    let (nobody, rina) = (stage.agent(), stage.agent_of("rina").await);
    let (pages, mut asks) = (blance_web::pages(), Vec::new());
    for visitor in [nobody, rina] {
        for (method, path) in pages.list() {
            for (asked, tail) in [
                (method.clone(), ""),
                (Method::HEAD, ""),
                (Method::PUT, ""),
                (Method::GET, "?return_to=a&return_to=b&t=a&t=b&next=a&next=b&client_id=1&client_id=2"),
                (Method::GET, "?t=%ff%0d%0aSet-Cookie:x=1&return_to=%0d%0aX:1&next=%0d%0aX:1&code=%0d%0a"),
            ] {
                let mut agent = visitor.clone();
                asks.push(async move {
                    let got = agent.ask(asked.clone(), &format!("{path}{tail}"), &[], None).await;
                    let at = format!("{asked} {path}{} -> {}", if tail.is_empty() { "" } else { "?.." }, got.status);
                    assert!(!got.headers.contains_key("x"), "{at}");
                    check(&got, &at)
                });
            }
        }
    }
    assert!(asks.len() > 500, "{}", asks.len());
    // More than a thousand requests, some at the same time.
    let mut bad: Vec<_> = futures_util::stream::iter(asks).buffer_unordered(12).concat().await;
    bad.sort();
    bad.dedup();
    assert!(bad.is_empty(), "{bad:#?}");
}

#[tokio::test]
async fn nothing_leads_to_another_website() {
    let site = url::Url::parse("https://example.test/login").unwrap();
    let heads = ["/app", "/authorize", "/device", "/confirm", "/", "", "//", "http:", "/app/", "/app?", "/app#"];
    let mids = [
        "", "/", "\\", "//", "/..", "/.", ";", "@", ":", "\t", "\n", "\r\n", "%2f", "%5c", "%09", "?", "#", "/.\t./",
        "\u{ff0f}", "\u{0}",
    ];
    let tails =
        ["", "evil.example", "/evil.example", "//evil.example", "@evil.example", "../../logout", "\\\\evil.example"];
    let mut taken = 0;
    for h in heads {
        for m in mids {
            for n in mids {
                for t in tails {
                    let wish = format!("{h}{m}{n}{t}");
                    if let Some(to) = return_to(&wish) {
                        taken += 1;
                        let there = site.join(&to).unwrap();
                        assert_eq!(there.origin(), site.origin(), "{wish}");
                        assert!(
                            ["/app", "/authorize", "/device", "/confirm"].iter().any(|p| there.path().starts_with(p)),
                            "{wish} -> {there}"
                        );
                    }
                }
            }
        }
    }
    assert!(taken > 0, "our own pages are taken");
    let stage = Stage::open().await;
    stage.customer("rina").await;
    for wish in ["//evil.example", "/\\evil.example", "https://evil.example", "/app//evil.example", "/logout"] {
        let mut agent = stage.agent();
        agent.get("/login").await;
        let got = agent.send("/login", &[("login", "rina"), ("password", PASSWORD), ("return_to", wish)]).await;
        assert_eq!(got.leads_to(), "/app");
        let q: String = url::form_urlencoded::byte_serialize(wish.as_bytes()).collect();
        assert_eq!(agent.get(&format!("/login?return_to={q}")).await.leads_to(), "/app");
        assert_eq!(agent.get(&format!("/confirm?next={q}")).await.leads_to(), "/app/account");
        assert_eq!(agent.get(&format!("/app/email?return_to={q}")).await.leads_to(), "/app");
    }
}

#[tokio::test]
async fn names_never_become_markup() {
    let stage = Stage::open().await;
    stage.customer("rina").await;
    let evil = "</title>\"'><form action=/logout><img src=x>{{7*7}}";
    let mut agent = stage.agent();
    let mut pages = Vec::new();
    agent.get("/login").await;
    pages.push(agent.send("/login", &[("login", evil), ("password", "x")]).await);
    agent.get("/signup").await;
    pages.push(
        agent.send("/signup", &[("username", evil), ("email", evil), ("country", evil), ("account_kind", evil)]).await,
    );
    agent.get("/forgot").await;
    pages.push(agent.send("/forgot", &[("email", evil)]).await);
    let mut rina = stage.agent_of("rina").await;
    let q: String = url::form_urlencoded::byte_serialize(evil.as_bytes()).collect();
    pages.push(rina.get(&format!("/authorize?client_id=blance-cli&redirect_uri=http%3A%2F%2F127.0.0.1%3A49152%2Fcallback&code_challenge={CHALLENGE}&code_challenge_method=S256&state={q}&scope=account%3Aread&device_name={q}")).await);
    rina.get("/device").await;
    pages.push(rina.send("/device/check", &[("code", evil)]).await);
    for page in pages {
        assert!(page.status == 200 || page.status == 422, "{} {}", page.path, page.status);
        assert_eq!(
            (
                page.count("img[src=x]"),
                page.body.contains("<form action=/logout>"),
                page.body.contains("49") && page.body.contains(">49<")
            ),
            (0, false, false),
            "{}",
            page.path
        );
    }
}

/// Everything that is seen of a sign-up for an address with and without an account.
#[tokio::test]
async fn a_sign_up_never_tells_who_has_an_account() {
    let stage = Stage::open().await;
    stage.customer("rina").await;
    let mut seen = Vec::new();
    for (name, email) in [("budi", "rina@example.com"), ("citra", "raul@example.com")] {
        let mut a = stage.agent();
        a.headers.push(("x-real-ip", format!("198.51.100.{}", name.len())));
        let mut log = Vec::new();
        a.get("/signup").await;
        let fields =
            [("username", name), ("email", email), ("password", NEW), ("account_kind", "person"), ("terms", "yes")];
        let mut got = a.send("/signup", &fields).await;
        for step in 0..14 {
            log.push(format!("{step} {} {} {}", got.status, got.header("location"), got.words()));
            if got.status == 303 {
                got = a.follow(got).await;
                log.push(format!("{step} {} {}", got.status, got.words()));
            }
            stage.settle().await;
            if step == 7 {
                stage.db.clock.advance(std::time::Duration::from_secs(61));
                a.get("/signup/verify").await;
                got = a.send("/signup/resend", &[]).await;
            } else {
                let page = a.get("/signup/verify").await;
                log.push(format!("{step} {}", page.words()));
                // After five wrong codes there is no field any more.
                let has_field = page.count("#code") == 1;
                got = if has_field { a.send("/signup/verify", &[("code", "x")]).await } else { page };
            }
        }
        seen.push(log.into_iter().map(|l| l.replace(email, "?")).collect::<Vec<_>>());
    }
    // The clock goes on between the two, so the times differ.
    let without_times = |line: &String| -> String {
        line.split(' ').filter(|word| !word.contains("\u{a0}WIB")).collect::<Vec<_>>().join(" ")
    };
    for (a, b) in seen[0].iter().zip(&seen[1]) {
        assert_eq!(without_times(a), without_times(b));
    }
}

#[tokio::test]
async fn the_bot_check_cannot_be_left_out_or_used_twice_or_elsewhere() {
    let stage = Plan { turnstile: true, ..Plan::default() }.open().await;
    stage.customer("rina").await;
    let used = stage.turnstile.token("forgot");
    let cases = [
        ("none", String::new(), false),
        ("of sign-in", stage.turnstile.token("login"), false),
        ("of another site", stage.turnstile.token_for("forgot", "evil.example"), false),
        ("right", used.clone(), true),
        ("used", used, false),
    ];
    for (what, token, good) in cases {
        let mut a = stage.agent();
        a.get("/forgot").await;
        let got = a.send("/forgot", &[("email", "rina@example.com"), ("cf-turnstile-response", &token)]).await;
        assert_eq!(got.status == 303, good, "{what}: {}", got.status);
        let mut a = stage.agent();
        a.get("/signup").await;
        let got = a
            .send(
                "/signup",
                &[
                    ("username", "budi"),
                    ("email", "b@example.com"),
                    ("password", NEW),
                    ("account_kind", "person"),
                    ("terms", "yes"),
                    ("cf-turnstile-response", &token),
                ],
            )
            .await;
        assert_eq!(got.status, 422, "sign-up with a token {what}");
    }
}

async fn evil(link: String) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = format!("http://127.0.0.1:{}/", listener.local_addr().unwrap().port());
    let app = Router::new().route(
        "/",
        get(move || async move { Html(format!("<!doctype html><a id=go href=\"{link}\">win a prize</a>")) }),
    );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    at
}

async fn ask_link(stage: &Stage, name: &str) -> String {
    let mut agent = stage.agent();
    agent.get("/forgot").await;
    let to = format!("{name}@example.com");
    agent.send("/forgot", &[("email", &to)]).await;
    stage.settle().await;
    stage.smtp.mails_to(&to).pop().unwrap().links().into_iter().find(|l| l.contains("/reset?t=")).unwrap()
}

/// The same as in `takeover`, in Chromium with a page on another website.
#[tokio::test]
async fn in_a_browser_a_link_elsewhere_does_not_turn_the_open_reset_form_to_another_account() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::open().await;
    stage.customer("rina").await;
    stage.customer("mallory").await;
    let (hers, his) = (ask_link(&stage, "rina").await, ask_link(&stage, "mallory").await);
    let tab = stage.page(&browser, Look::desktop(), None).await;
    tab.goto(&hers).await;
    let other = tab.another(Look::desktop()).await;
    other.goto(&evil(his).await).await;
    other.click("#go").await;
    other.wait_for("#password").await;
    tab.fill("#password", NEW).await;
    tab.click("main form .button").await;
    tab.wait_for_text(".auth-says", "nothing was changed").await;
    stage.picture(&tab, "reset-other-link").await;
    tab.goto(&hers).await;
    tab.fill("#password", NEW).await;
    tab.click("main form .button").await;
    tab.wait_for("#login").await;
    assert_eq!(tab.attribute("#login", "value").await.as_deref(), Some("rina"));
}

/// Clear-Site-Data in a real browser.
#[tokio::test]
async fn in_a_browser_signing_out_keeps_the_cookie_that_protects_against_lock_outs() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::open().await;
    stage.customer("rina").await;
    let page = stage.page(&browser, Look::desktop(), Some("rina")).await;
    page.goto(&format!("{}/device", stage.url)).await;
    page.click("form[action='/logout'] button").await;
    page.wait_for("#login").await;
    let left: Vec<String> = page.cookies().await.into_iter().map(|(name, _)| name).collect();
    assert!(left.iter().any(|name| name == "__Host-known"), "{left:?}");
    assert!(!left.iter().any(|name| name == "__Host-session"), "{left:?}");
}

/// Sign in, allow the command line, arrive at the program.
#[tokio::test]
async fn in_a_browser_without_scripts_the_command_line_can_be_allowed() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::open().await;
    stage.customer("rina").await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = Router::new().route("/callback", get(|| async { Html("<!doctype html><h1 id=done>done</h1>") }));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let page = stage.page(&browser, Look::phone().without_script(), None).await;
    page.goto(&format!("{}{}", stage.url, authorize("pc").replace("49152", &port.to_string()))).await;
    page.fill("#login", "rina").await;
    page.fill("#password", PASSWORD).await;
    page.click("main form .button").await;
    page.wait_for("button[value=allow]").await;
    page.click("button[value=allow]").await;
    page.wait_for("#done").await;
    let url = page.url().await;
    assert!(url.contains("/callback?code=") && url.ends_with("&state=abc"), "{url}");
}
