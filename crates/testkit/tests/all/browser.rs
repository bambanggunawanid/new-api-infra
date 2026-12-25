use std::path::Path;
use std::process::Command;

use axum::Router;
use axum::http::{HeaderMap, header};
use axum::response::Html;
use axum::routing::get;
use blance_testkit::{Browser, Look, MockTurnstile, Problem, Server, eventually, serve};

use crate::SOON;

const HOME: &str = r##"<!doctype html><html lang="en"><title>Probe</title>
<meta name="viewport" content="width=device-width">
<style>:root{color-scheme:light dark} body{margin:0} #far{margin-top:3000px;display:block}
@media (prefers-color-scheme:dark){#theme::after{content:"dark"}}</style>
<h1 id="theme">Hello</h1>
<form action="/greet"><input id="name" name="name" value="old"><select id="pick" name="pick"><option value="a">A</option>
<option value="b">B</option></select><button id="send">Send</button></form>
<p id="keys"></p><button id="far">Far</button><p id="out">idle</p><noscript><p id="plain">no script</p></noscript>
<script>
far.onclick = () => { setTimeout(() => out.textContent = 'pressed', 30) };
document.getElementById('name').addEventListener('keydown', (e) => keys.textContent += e.key + ' ');
</script></html>"##;

async fn site() -> Server {
    let page = |headers: HeaderMap| async move {
        let cookie = headers.get(header::COOKIE).map_or("none".to_owned(), |c| c.to_str().unwrap().to_owned());
        ([(header::SET_COOKIE, "__Host-visit=1; Path=/; Secure; HttpOnly")], cookie)
    };
    let greet = |query: axum::extract::RawQuery| async move {
        Html(format!("<title>Greet</title><p id=got>{}</p>", query.0.unwrap_or_default()))
    };
    let bad = || async {
        let policy = "default-src 'self'; script-src 'self' 'sha256-x'; img-src 'self'";
        let page = "<title>Bad</title><script>alert('never')</script><img src=/missing.png><img src=http://other.invalid/a.png>";
        ([(header::CONTENT_SECURITY_POLICY, policy)], Html(page))
    };
    let loud = || async {
        Html(
            "<title>Loud</title><p id=o>-</p><script>console.log('fine');console.error('broken', 7);\
              o.textContent=String(confirm('Sure?'));fetch('/gone').catch(()=>{});setTimeout(()=>{throw new Error('thrown')},0)</script>",
        )
    };
    let router = Router::new()
        .route("/", get(|| async { Html(HOME) }))
        .route("/cookie", get(page))
        .route("/greet", get(greet))
        .route("/bad", get(bad))
        .route("/loud", get(loud))
        .route("/wide", get(|| async { Html("<div style='width:5000px'>wide</div>") }));
    serve(router).await
}

fn at(site: &Server, path: &str) -> String {
    format!("http://localhost:{}{path}", site.port())
}

#[tokio::test]
async fn a_page_is_opened_filled_in_clicked_and_photographed() {
    let Some(browser) = Browser::start().await else { return };
    let site = site().await;
    let page = browser.page(Look::desktop()).await;
    assert_eq!(page.goto(&at(&site, "/")).await, 200);
    assert_eq!((page.title().await.as_str(), page.text("#theme").await.as_str()), ("Probe", "Hello"));
    // Far below the fold: scrolled to, clicked, and its slow effect is waited for.
    page.click("#far").await;
    page.wait_for_text("#out", "pressed").await;
    page.type_text("#name", "er").await;
    assert_eq!(page.text("#keys").await, "e r");
    page.fill("#name", "Rina & Budi").await;
    page.choose("#pick", "b").await;
    page.press("Enter").await;
    page.wait_for_url("/greet").await;
    page.wait_for_text("#got", "name=Rina+%26+Budi&pick=b").await;
    assert_eq!(page.run("Promise.resolve({a: [1, document.title]})").await, serde_json::json!({"a": [1, "Greet"]}));
    page.goto(&at(&site, "/")).await;
    assert_eq!((page.count("button").await, page.attribute("#name", "value").await.as_deref()), (2, Some("old")));
    page.run("document.getElementById('theme').remove()").await;
    page.wait_until_gone("#theme").await;
    let (seen, whole) = (page.screenshot().await, page.screenshot_whole().await);
    let size = |png: &[u8]| [16, 20].map(|at| u32::from_be_bytes(png[at..at + 4].try_into().unwrap()));
    assert_eq!(size(&seen), [1_360, 860]);
    assert!(size(&whole)[1] > 3_000);
    assert_eq!(page.goto(&at(&site, "/nowhere")).await, 404);
    let found = page.take_problems().await;
    assert!(matches!(&found[..], [Problem::Request { status: 404, .. }]), "{found:?}");
    page.assert_clean().await;
}

#[tokio::test]
async fn size_theme_phone_and_scripts_are_as_asked() {
    let Some(browser) = Browser::start().await else { return };
    let site = site().await;
    let facts = "[innerWidth, devicePixelRatio, matchMedia('(prefers-color-scheme: dark)').matches, \
                 'ontouchstart' in window, navigator.userAgent.includes('Mobile')]";
    let phone = browser.page(Look::phone().dark()).await;
    phone.goto(&at(&site, "/")).await;
    assert_eq!(phone.run(facts).await, serde_json::json!([390, 2, true, true, true]));
    let desktop = browser.page(Look::size(320, 600).less_motion()).await;
    desktop.goto(&at(&site, "/")).await;
    assert_eq!(desktop.run(facts).await, serde_json::json!([320, 1, false, false, false]));
    assert_eq!(desktop.run("matchMedia('(prefers-reduced-motion: reduce)').matches").await, true);
    assert!(!desktop.scrolls_sideways().await);
    desktop.goto(&at(&site, "/wide")).await;
    assert!(desktop.scrolls_sideways().await);

    // Everything but the page's own scripts works without scripts.
    let plain = browser.page(Look::desktop().without_script()).await;
    plain.goto(&at(&site, "/")).await;
    assert_eq!(plain.text("#plain").await, "no script");
    plain.click("#far").await;
    plain.fill("#name", "Rina").await;
    assert_eq!(plain.text("#out").await, "idle");
    plain.click("#send").await;
    plain.wait_for_text("#got", "name=Rina&pick=a").await;
    plain.assert_clean().await;
}

#[tokio::test]
async fn cookies_belong_to_a_visitor_and_stay() {
    let Some(browser) = Browser::start().await else { return };
    let site = site().await;
    let one = browser.page(Look::desktop()).await;
    one.goto(&at(&site, "/cookie")).await;
    assert_eq!(one.text("body").await, "none");
    assert_eq!(one.cookies().await, [("__Host-visit".to_owned(), "1".to_owned())]);
    one.reload().await;
    one.wait_for_text("body", "__Host-visit=1").await;
    let tab = one.another(Look::desktop()).await;
    tab.goto(&at(&site, "/cookie")).await;
    assert_eq!(tab.text("body").await, "__Host-visit=1");
    let stranger = browser.page(Look::desktop()).await;
    stranger.goto(&at(&site, "/cookie")).await;
    assert_eq!(stranger.text("body").await, "none");
    tab.close().await;
    one.reload().await;
}

#[tokio::test]
async fn everything_that_goes_wrong_on_a_page_is_noted() {
    let Some(browser) = Browser::start().await else { return };
    let site = site().await;
    let page = browser.page(Look::desktop()).await;
    page.goto(&at(&site, "/bad")).await;
    let found = eventually(SOON, async || Some(page.problems().await).filter(|all| all.len() >= 3)).await;
    let policy: Vec<_> = found.iter().filter(|p| matches!(p, Problem::Policy(_))).collect();
    assert!(policy.len() >= 2, "a script and a picture were kept out: {found:?}");
    let missing = |p: &Problem| matches!(p, Problem::Request { url, status: 404, .. } if url.ends_with("/missing.png"));
    assert!(found.iter().any(missing), "{found:?}");
    page.take_problems().await;

    page.goto(&at(&site, "/loud")).await;
    page.wait_for_text("#o", "true").await;
    let wanted = [
        Problem::Console("broken 7".to_owned()),
        Problem::Dialog("Sure?".to_owned()),
        Problem::Request { url: at(&site, "/gone"), status: 404, reason: String::new() },
    ];
    let found = eventually(SOON, async || {
        let all = page.problems().await;
        let complete = wanted.iter().all(|one| all.contains(one)) && all.len() >= 4;
        if complete { Ok(all) } else { Err(all) }
    })
    .await;
    assert_eq!(found.len(), 4, "{found:?}");
    assert!(found.iter().any(|p| matches!(p, Problem::Exception(text) if text.contains("thrown"))), "{found:?}");
    // No name but localhost has an address.
    page.take_problems().await;
    page.goto(&at(&site, "/")).await;
    page.run("fetch('https://example.com/').catch(() => 'blocked')").await;
    let found = page.problems().await;
    assert!(matches!(&found[..], [Problem::Request { status: 0, .. }]), "{found:?}");
}

#[tokio::test]
async fn the_widget_of_the_turnstile_stand_in_fills_in_a_token_that_works() {
    let Some(browser) = Browser::start().await else { return };
    let turnstile = MockTurnstile::start().await;
    let page_html = format!(
        "<title>Sign up</title><form><div class=cf-turnstile data-action=signup></div></form>\
         <script src=\"http://localhost:{}/turnstile/v0/api.js\" async defer></script>",
        turnstile.port()
    );
    let site = serve(Router::new().route("/", get(|| async move { Html(page_html) }))).await;
    let page = browser.page(Look::desktop()).await;
    page.goto(&at(&site, "/")).await;
    page.wait_for("[name=cf-turnstile-response]").await;
    let token = page.run("document.querySelector('[name=cf-turnstile-response]').value").await;
    let ask = [("secret", turnstile.secret()), ("response", token.as_str().unwrap())];
    let url = format!("{}/turnstile/v0/siteverify", turnstile.url());
    for wanted in [true, false] {
        let answer = blance_testkit::plain_client().post(&url).form(&ask).send().await.unwrap();
        let answer: serde_json::Value = answer.json().await.unwrap();
        assert_eq!(answer["success"], wanted);
        assert!(!wanted || answer["action"] == "signup");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn twelve_pages_work_at_the_same_time() {
    let Some(browser) = Browser::start().await else { return };
    let site = site().await;
    let pages = (0..12).map(|number| {
        let (browser, url) = (browser.clone(), at(&site, "/"));
        tokio::spawn(async move {
            let page = browser.page(Look::size(400 + number, 500)).await;
            page.goto(&url).await;
            page.fill("#name", &format!("visitor{number}")).await;
            page.click("#send").await;
            page.wait_for_text("#got", &format!("name=visitor{number}&")).await;
            page.assert_clean().await;
        })
    });
    for page in pages.collect::<Vec<_>>() {
        page.await.unwrap();
    }
}

fn processes_of(folder: &Path) -> usize {
    let mark = folder.display().to_string();
    let all = std::fs::read_dir("/proc").unwrap().flatten();
    all.filter_map(|entry| std::fs::read(entry.path().join("cmdline")).ok())
        .filter(|line| String::from_utf8_lossy(line).contains(&mark))
        .count()
}

/// The profile folder of a browser process, read from its command line.
fn profile(process: u32) -> std::path::PathBuf {
    let line = std::fs::read(format!("/proc/{process}/cmdline")).unwrap();
    let line = String::from_utf8_lossy(&line).into_owned();
    line.split('\0').find_map(|part| part.strip_prefix("--user-data-dir=")).unwrap().into()
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn chromium_and_its_folder_are_gone_after_a_failed_test() {
    let Some(browser) = Browser::start().await else { return };
    let folder = profile(browser.process());
    assert!(processes_of(&folder) > 0 && folder.exists());
    let failing = tokio::spawn(async move {
        let page = browser.page(Look::desktop()).await;
        page.goto("about:blank").await;
        assert_eq!(page.title().await, "something else");
    });
    assert!(failing.await.unwrap_err().is_panic());
    eventually(SOON, async || processes_of(&folder) == 0 && !folder.join("DevToolsActivePort").exists()).await;
}

#[test]
fn without_chromium_a_test_is_skipped_with_a_message() {
    // The test program runs itself, because the environment belongs to the whole process.
    if std::env::var_os("ONLY_ASK_FOR_A_BROWSER").is_some() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        assert!(runtime.block_on(Browser::start()).is_none());
        return;
    }
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "browser::without_chromium_a_test_is_skipped_with_a_message", "--nocapture"])
        .env("ONLY_ASK_FOR_A_BROWSER", "1")
        .env("CHROMIUM", "/nowhere")
        .env_remove("BLANCE_NEEDS_BROWSER")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("no Chromium is installed"));
}
