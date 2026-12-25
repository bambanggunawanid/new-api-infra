//! E33: the pages for what went wrong (50-web.md 1, "Error pages"), each reached in the way in which people reach it, and the
//! two that nginx shows by itself while no server answers.

use std::path::{Path, PathBuf};

use axum::Router;
use axum::response::IntoResponse as _;
use axum::routing::get;
use blance_e2e::{Before, Stack};
use blance_testkit::{Look, Page, serve};
use http::{HeaderMap, HeaderName, HeaderValue, StatusCode};

use crate::browser;
use crate::matrix::{Chooser, Way, check, look_at, nothing_in};

/// Sends the form of a page as somebody does who presses its button.
async fn press(page: &Page, form: &str, head: &str) {
    page.take_problems().await;
    page.click(&format!("form[action='{form}'] button:not([type=button])")).await;
    page.wait_for_text("h1", head).await;
}

/// The heading that belongs to a status, from the text that the website is made of.
fn head_of(status: u16) -> String {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../site/content/errors/{status}.md"));
    let text = std::fs::read_to_string(&file).unwrap_or_else(|error| panic!("{}: {error}", file.display()));
    let line = text.lines().find_map(|line| line.strip_prefix("title = ")).unwrap_or_else(|| panic!("{text}"));
    line.trim_matches('"').to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn e33_every_page_about_a_fault_keeps_the_rules_and_says_what_happened() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let page = stack.window(&browser().await, Look::desktop(), &rina).await;
    let mut visitor = stack.visitor();
    visitor.sign_in(&rina).await;
    let cookies = visitor.cookies.clone();
    let site = &stack.site;
    let (mut wrong, mut chooser) = (Vec::new(), Chooser::default());
    // Several tries: the lock below makes one of them wait for five seconds.
    for (number, way) in chooser.next(false).into_iter().enumerate() {
        page.take_cookies(site, cookies.iter().map(|(name, value)| (name.as_str(), value.as_str()))).await;
        // An address that only takes forms.
        look_at(&page, &format!("{site}/logout"), 405, way, &mut wrong).await;
        assert_eq!(page.text("h1").await, head_of(405));

        // A form that is too long.
        look_at(&page, &format!("{site}/app/account"), 200, way, &mut wrong).await;
        page.run("document.querySelector('form[action=\"/logout\"] [name=_csrf]').value = 'x'.repeat(70000); 0").await;
        press(&page, "/logout", &head_of(413)).await;
        check(&page, "a form too long", (413, 413), way, &mut wrong).await;

        // The database gives nothing: the page says so and names the request.
        stack.db.sql("ALTER TABLE sessions RENAME TO sessions_away").await;
        look_at(&page, &format!("{site}/app"), 500, way, &mut wrong).await;
        stack.db.sql("ALTER TABLE sessions_away RENAME TO sessions").await;
        assert_eq!(page.text("h1").await, head_of(500));
        assert!(page.text(".foot").await.contains("Request ID"), "the text asks for it: {}", page.text(".foot").await);
        assert_eq!(page.goto(&format!("{site}/app")).await, 200, "it was the database");

        // Somebody holds the database for longer than anybody waits.
        if number == 0 || way.width == 320 {
            busy(&stack, &page, way, &mut wrong).await;
        }

        // More forms within a minute than a person sends.
        visitor.get("/app/account").await;
        let theme = visitor.form("/logout", &[]).replace("_once=", "_none=");
        for _ in 0..61 {
            visitor.post("/app/account/telegram", &theme).await;
        }
        look_at(&page, &format!("{site}/app/account"), 200, way, &mut wrong).await;
        press(&page, "/logout", &head_of(429)).await;
        check(&page, "too many forms", (429, 429), way, &mut wrong).await;
        stack.advance(std::time::Duration::from_secs(61)).await;
    }
    nothing_in(&wrong);
    stack.db.is_sound().await;
}

async fn busy(stack: &Stack, page: &Page, way: Way, wrong: &mut Vec<String>) {
    look_at(page, &format!("{}/app/keys/new", stack.site), 200, way, wrong).await;
    page.fill("#name", "in-vain").await;
    let file = stack.folder().join("blance.db");
    let lock = rusqlite::Connection::open(file).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    page.take_problems().await;
    page.click(".new-key button.button").await;
    page.wait_for_text("h1", &head_of(503)).await;
    lock.execute_batch("ROLLBACK").unwrap();
    check(page, "a busy database", (503, 503), way, wrong).await;
    let made = "SELECT count(*) FROM api_keys WHERE name = 'in-vain'";
    assert_eq!(stack.db.one::<i64>(made).await, 0, "the page says that nothing was done");
}

/// What the console says when it refuses.
#[tokio::test(flavor = "multi_thread")]
async fn e33_the_refusals_of_the_console_keep_the_rules() {
    let stack = Stack::start().await;
    let mut ayu = stack.desk("ayu").await;
    let mut dewi = stack.staff("dewi").await;
    let on = blance_e2e::ACTIONS.iter().find(|action| action.path.ends_with("{provider}/on")).unwrap();
    assert_eq!(on.before, Before::ProviderOff);
    let scene = stack.scene(on).await;
    let browser = browser().await;
    let (mut wrong, mut chooser) = (Vec::new(), Chooser::default());
    let window = async |visitor: &blance_e2e::Visitor| {
        let page = browser.page(Look::desktop()).await;
        page.take_cookies(&stack.ops, visitor.cookies.iter().map(|(name, value)| (name.as_str(), value.as_str())))
            .await;
        page
    };
    ayu.page("/me").await;
    dewi.page("/me").await;
    let (owner, staff) = (window(&ayu.visitor).await, window(&dewi.visitor).await);
    let limits = format!("/customers/{}/limits", stack.customer("rina").await.buyer.id);
    for way in chooser.next(false) {
        look_at(&staff, &format!("{}{limits}", stack.ops), 403, way, &mut wrong).await;
        assert!(staff.text("h1").await.contains("Only an owner"), "{}", staff.text("h1").await);
        look_at(&staff, &format!("{}/nothing-here", stack.ops), 404, way, &mut wrong).await;
        // Somebody else was faster.
        look_at(&owner, &format!("{}{}", stack.ops, scene.path), 200, way, &mut wrong).await;
        owner.run("document.querySelectorAll('main [name=shown]').forEach(e => { e.value = 'older' }); 0").await;
        owner.take_problems().await;
        owner.click(&format!("form[action='{}'] button[value=do], form[action='{0}'] button", scene.to())).await;
        owner.wait_for_text("main", "This has changed since you opened it").await;
        check(&owner, "a form of a changed thing", (409, 409), way, &mut wrong).await;
    }
    nothing_in(&wrong);
}

/// The lines `add_header` of a file for nginx.
fn headers_of(file: &Path) -> HeaderMap {
    let text = std::fs::read_to_string(file).unwrap();
    let lines = text.lines().filter_map(|line| line.trim().strip_prefix("add_header "));
    let headers = lines.map(|line| {
        let (name, value) = line.split_once(' ').unwrap();
        let value = value.trim().trim_end_matches(';').trim_end_matches("always").trim().trim_matches('"');
        (name.parse::<HeaderName>().unwrap(), HeaderValue::from_str(value).unwrap())
    });
    headers.collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn e33_the_pages_that_nginx_shows_by_itself_keep_the_rules() {
    let edge = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../deploy/compose/edge");
    let headers = headers_of(&edge.join("parts/page-headers.conf"));
    assert!(headers.contains_key("content-security-policy") && headers.len() >= 6, "{headers:?}");
    let pages: Vec<String> = std::fs::read_dir(edge.join("pages"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    let conf = std::fs::read_to_string(edge.join("web.conf")).unwrap();
    let mut router = Router::new();
    for name in &pages {
        assert!(conf.contains(&format!("location = /{name}")), "{name} is served by nobody");
        let body = std::fs::read(edge.join("pages").join(name)).unwrap();
        let is_page = name.ends_with(".html");
        let (status, kind) =
            if is_page { (StatusCode::SERVICE_UNAVAILABLE, "text/html") } else { (StatusCode::OK, "text/css") };
        let headers = headers.clone();
        let answer = move || async move { (status, headers, [("content-type", kind)], body).into_response() };
        router = router.route(&format!("/{name}"), get(answer));
    }
    let server = serve(router).await;
    let page = browser().await.page(Look::desktop()).await;
    let (mut wrong, mut chooser) = (Vec::new(), Chooser::default());
    let texts = pages.iter().filter(|name| name.ends_with(".html"));
    for name in texts.clone() {
        for way in chooser.next(false) {
            look_at(&page, &format!("{}/{name}", server.url()), 503, way, &mut wrong).await;
            let words = page.text("main").await;
            assert!(words.contains("charged") || words.contains("credit"), "{name} is silent about the money: {words}");
            assert_ne!(
                page.run("getComputedStyle(document.querySelector('main')).maxWidth").await,
                "none",
                "no styles"
            );
        }
    }
    assert!(texts.count() >= 2);
    nothing_in(&wrong);
}
