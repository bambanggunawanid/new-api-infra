//! E33: the public website, for a visitor and for a customer, and the pages that say what went wrong.

use blance_e2e::{PATIENCE, Stack, addresses_of};
use blance_testkit::{Look, eventually};

use crate::browser;
use crate::matrix::{Chooser, axe, check, look_at, nothing_in};

/// Files for programs, and addresses that only lead on.
const NO_PAGE: &[&str] = &[
    "/.well-known/blance.json",
    "/.well-known/security.txt",
    "/apple-touch-icon.png",
    "/apps/",
    "/assets/{file}",
    "/docs",
    "/docs/{name}/",
    "/docs/{name}/index.html",
    "/favicon.svg",
    "/index.html",
    "/install.ps1",
    "/install.sh",
    "/llms.txt",
    "/og.png",
    "/pay/return",
    "/pay/return/",
    "/privacy.html",
    "/robots.txt",
    "/sitemap.xml",
    "/terms.html",
];

#[tokio::test(flavor = "multi_thread")]
async fn e33_every_page_of_the_website_keeps_the_rules_in_every_size_and_theme() {
    let stack = Stack::start().await;
    let map = stack.visitor().get("/sitemap.xml").await.body;
    let mut paths: Vec<String> = map
        .split("<loc>")
        .skip(1)
        .map(|rest| rest.split("</loc>").next().unwrap().trim_start_matches(&stack.site).to_owned())
        .map(|path| if path.is_empty() { "/".to_owned() } else { path })
        .collect();
    assert!(paths.iter().filter(|path| path.starts_with("/docs/")).count() >= 20, "{paths:?}");
    for address in addresses_of("site").into_iter().map(|address| address.path) {
        let is_there = paths.contains(&address) || address == "/docs/{name}" || address == "/docs/search";
        assert!(is_there || NO_PAGE.contains(&address.as_str()), "{address} is neither looked at nor named as no page");
    }
    paths.extend(["/docs/search?q=cap", "/docs/search?q=nothing-like-this"].map(str::to_owned));
    paths.push("/a-page-that-was-never-there".to_owned());
    let rina = stack.customer("rina").await;
    let mut visitor = stack.visitor();
    visitor.sign_in(&rina).await;
    let browser = browser().await;
    let mut chooser = Chooser::default();
    let todo: Vec<_> = paths.iter().map(|path| (path, chooser.next(false))).collect();
    // Four windows beside each other: two of a visitor, two of a customer who is signed in.
    let looks = (0..4).map(|window| {
        let (browser, stack, todo, visitor) = (&browser, &stack, &todo, &visitor);
        async move {
            let page = browser.page(Look::desktop()).await;
            if window >= 2 {
                let cookies = visitor.cookies.iter().map(|(name, value)| (name.as_str(), value.as_str()));
                page.take_cookies(&stack.site, cookies).await;
            }
            let mut wrong = Vec::new();
            for (number, (path, ways)) in todo.iter().enumerate() {
                let is_first = *path == "/";
                if number % 4 != window && !is_first {
                    continue;
                }
                let status = if path.contains("never-there") { 404 } else { 200 };
                for way in ways {
                    look_at(&page, &format!("{}{path}", stack.site), status, *way, &mut wrong).await;
                }
            }
            page.close().await;
            wrong
        }
    });
    nothing_in(&futures_util::future::join_all(looks).await.concat());
}

/// A form that is out of date is the most common mistake that nobody made: the page says so and nothing was done.
#[tokio::test(flavor = "multi_thread")]
async fn e33_the_page_after_a_form_that_is_out_of_date_keeps_the_rules() {
    let stack = Stack::start().await;
    let browser = browser().await;
    let page = browser.page(Look::desktop()).await;
    let (mut wrong, mut chooser) = (Vec::new(), Chooser::default());
    for way in chooser.next(false) {
        look_at(&page, &format!("{}/forgot", stack.site), 200, way, &mut wrong).await;
        page.run("document.querySelector('.form [name=_csrf]').value = 'from-yesterday'").await;
        page.fill("[name=email]", "rina@example.com").await;
        page.take_problems().await;
        page.click(".form button.is-wide").await;
        page.wait_for_text("h1", "out of date").await;
        check(&page, "a form out of date", (403, 403), way, &mut wrong).await;
    }
    nothing_in(&wrong);
}

/// The looks of the other tests find nothing only because nothing is wrong: here a page is spoiled in each way.
#[tokio::test(flavor = "multi_thread")]
async fn e33_what_is_wrong_with_a_page_is_seen() {
    assert!(axe().is_some(), "no page was read by axe-core: set BLANCE_AXE to axe.min.js");
    let stack = Stack::start().await;
    let page = browser().await.page(Look::desktop()).await;
    let way = Chooser::default().next(false).into_iter().find(|way| way.scripts).unwrap();
    let mut wrong = Vec::new();
    look_at(&page, &format!("{}/terms", stack.site), 200, way, &mut wrong).await;
    nothing_in(&wrong);
    look_at(&page, &format!("{}/terms.html", stack.site), 200, way, &mut wrong).await;
    assert!(wrong.len() == 1 && wrong[0].contains("leads to"), "{wrong:?}");
    for (spoil, seen) in [
        (
            "(() => { const wide = document.createElement('div'); wide.style.minWidth = '3000px'; wide.append('x'); document.querySelector('main').append(wide); })()",
            "scrolls sideways",
        ),
        ("document.body.append(Object.assign(document.createElement('img'), {src: '/favicon.svg'}))", "axe"),
        (
            "document.body.append(Object.assign(document.createElement('img'), {src: 'https://example.com/x.png', alt: ''}))",
            "policy",
        ),
        ("fetch('/nothing-here')", "404"),
        ("setTimeout(() => { throw new Error('broken') }, 0)", "script error"),
    ] {
        page.goto(&format!("{}/terms", stack.site)).await;
        page.take_problems().await;
        page.run(&format!("{spoil}; 0")).await;
        let found = eventually(PATIENCE, || async {
            let mut wrong = Vec::new();
            check(&page, "a spoiled page", (200, 200), way, &mut wrong).await;
            let all = wrong.join("\n");
            if all.contains(seen) { Ok(()) } else { Err(format!("no {seen:?} in what was found: {all}")) }
        });
        found.await;
    }
}
