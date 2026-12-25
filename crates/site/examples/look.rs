//! Shows the public pages with sample data, and takes pictures of them:
//! `cargo run -p blance-site --example look -- <folder> [words of names …]`, or `-- --serve` to look at them in a browser.
#![allow(clippy::unwrap_used, clippy::panic, clippy::print_stdout, reason = "a tool for people who build pages")]

#[path = "../tests/it/common.rs"]
#[allow(dead_code, reason = "the helpers of the tests")]
mod common;

use blance_testkit::{Browser, Look};
use common::Plan;

/// Name, address, and whether the visitor has an account.
const PAGES: &[(&str, &str, &str)] = &[
    ("landing", "/", ""),
    ("landing-signed-in", "/", "in"),
    ("landing-closed-empty", "/", "closed"),
    ("docs", "/docs/", ""),
    ("quickstart", "/docs/quickstart", ""),
    ("models", "/docs/models", ""),
    ("errors", "/docs/errors", ""),
    ("billing", "/docs/billing", ""),
    ("coding-tools", "/docs/coding-tools", ""),
    ("search", "/docs/search?q=cap+key", ""),
    ("terms", "/terms", ""),
    ("apps", "/apps", ""),
    ("apps-with-files", "/apps", "files"),
    ("error", "/nothing", ""),
];

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let base = Plan { sample: true, crypto: true, country: Some("SG"), ..Plan::default() };
    if args.first().is_some_and(|a| a == "--serve") {
        let service = base.clone().open().await;
        let server = service.on_a_port().await;
        println!("{}", server.url());
        std::future::pending::<()>().await;
    }
    let folder = args.first().map_or("target/look", String::as_str);
    std::fs::create_dir_all(folder).unwrap();
    let browser = Browser::start().await.unwrap();
    if args.get(1).is_some_and(|a| a == "motion") {
        // The picture of the first page while it moves.
        let service = base.open().await;
        let server = service.on_a_port().await;
        for (size, look) in [("1360", Look::desktop()), ("390", Look::phone())] {
            let page = browser.page(look).await;
            page.goto(&format!("{}/", server.url())).await;
            page.run("document.querySelector('.scene').scrollIntoView({block: 'center', behavior: 'instant'})").await;
            for (n, seconds) in [0.3, 1.0, 2.2, 2.7, 4.0].into_iter().enumerate() {
                let set = format!(
                    "document.getAnimations().forEach(a => {{ a.pause(); a.currentTime = {seconds} * 1000; }})"
                );
                page.run(&set).await;
                std::fs::write(format!("{folder}/motion-{size}-{n}.png"), page.screenshot().await).unwrap();
            }
            page.click(".moments label:nth-of-type(2)").await;
            std::fs::write(format!("{folder}/motion-{size}-5.png"), page.screenshot().await).unwrap();
        }
        return;
    }
    for (name, path, kind) in PAGES {
        let looks = [
            ("1360", Look::desktop()),
            ("1360-dark", Look::desktop().dark()),
            ("390", Look::phone()),
            ("390-dark", Look::phone().dark()),
            ("1920", Look::size(1_920, 1_080)),
            ("768", Look::size(768, 900)),
            ("1024", Look::size(1_024, 800)),
            ("320", Look::size(320, 640)),
        ];
        let looks: Vec<_> = looks
            .into_iter()
            .filter(|(size, _)| {
                (args.len() < 2 && size.contains('0') && !["1920", "768", "1024", "320"].contains(size))
                    || args.iter().skip(1).any(|w| format!("{name}@{size}").starts_with(w.as_str()))
            })
            .collect();
        if looks.is_empty() {
            continue;
        }
        let files = common::downloads("1.4.0").await;
        let plan = match *kind {
            "in" => Plan { sample: true, signed_in: true, ..Plan::default() },
            "closed" => Plan { closed: true, models: false, bank: false, ..Plan::default() },
            "files" => Plan { downloads: Some((files.1.clone(), files.2.clone())), ..base.clone() },
            _ => base.clone(),
        };
        let service = plan.open().await;
        service.site.read_downloads().await.unwrap();
        let server = service.on_a_port().await;
        for (size, look) in looks {
            let look_is_phone = look.phone;
            let look = Look { less_motion: true, ..look };
            let page = browser.page(look).await;
            if *kind == "in" {
                page.goto(&format!("{}/robots.txt", server.url())).await;
                page.run("document.cookie = '__Host-session=x; Path=/; Secure'").await;
            }
            page.goto(&format!("{}{path}", server.url())).await;
            // On a phone the page grows with what is too wide, so the width that was asked for decides.
            let wide = page.scrolls_sideways().await
                || (look_is_phone && page.run("document.documentElement.scrollWidth > screen.width").await == true);
            if wide {
                let who = "[...document.querySelectorAll('body *')].filter(e => e.getBoundingClientRect().right > screen.width + 1).slice(0, 40).map(e => e.tagName + '.' + e.getAttribute('class') + Math.round(e.getBoundingClientRect().right)).join(' ')";
                println!("{}", page.run(who).await);
            }
            std::fs::write(format!("{folder}/{name}-{size}.png"), page.screenshot_whole().await).unwrap();
            println!("{name}-{size}{}", if wide { "  SCROLLS SIDEWAYS" } else { "" });
            page.close().await;
        }
    }
}
