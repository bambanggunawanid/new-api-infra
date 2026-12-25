//! What the public pages said and offered before they were rebuilt, and no other test names.

use blance_ui::check;
use scraper::{Html, Selector};
use serde_json::json;

use crate::common::{Plan, set};

/// The words of a page, with ordinary spaces.
fn plain(html: &str) -> String {
    check::reading(html).replace('\u{a0}', " ")
}

/// The words of every element that fits.
fn each(html: &str, css: &str) -> Vec<String> {
    let page = Html::parse_document(html);
    let words = |e: scraper::ElementRef| e.text().collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    page.select(&Selector::parse(css).unwrap()).map(words).collect()
}

fn attribute(html: &str, css: &str, name: &str) -> Option<String> {
    let page = Html::parse_document(html);
    page.select(&Selector::parse(css).unwrap()).next()?.attr(name).map(str::to_owned)
}

/// PAR-170: the text for a coding assistant stands on the page, and the button copies exactly it.
#[tokio::test]
async fn par_170_the_setup_prompt_says_everything_a_coding_assistant_needs() {
    let html = Plan::default().open().await.get("/").await.text();
    assert_eq!(attribute(&html, ".hero [data-copy]", "data-copy").as_deref(), Some("#setup-prompt"));
    assert_eq!(each(&html, ".hero [data-copy]"), ["Copy setup prompt"]);
    let prompt = each(&html, "#setup-prompt").pop().unwrap();
    for part in [
        "set the base URL to http://api.localhost:4000/v1.",
        "set the base URL to http://api.localhost:4000, without /v1.",
        "environment variable BLANCE_API_KEY",
        "Do not retry 401, 402 or 403.",
        "http://localhost:4000/docs/.",
    ] {
        assert!(prompt.contains(part), "{part}\n{prompt}");
    }
}

/// PAR-171, PAR-176: every part of the first page, in its order, and the ways out of its head and its foot.
#[tokio::test]
async fn par_171_the_first_page_has_all_its_parts() {
    let service = Plan::default().open().await;
    set(&service.db, "brand.status_url", json!("https://status.blance.example")).await;
    let html = service.get("/").await.text();
    let heads = each(&html, "main h1, main h2");
    assert_eq!(
        heads,
        [
            "No key can spend past its cap.",
            "Models and pricing",
            "What Rp 100.000 buys",
            "Keep your code. Change two lines.",
            "The key stops at the cap.",
            "Every request shows its cost.",
            "Add credit when you need it",
            "Four steps to the first answer",
            "Questions",
            heads.last().unwrap().as_str(),
        ]
    );
    assert_eq!(each(&html, ".caps > li").len(), 3, "three example keys");
    assert!(each(&html, ".change .tabset label").len() >= 4, "{:?}", each(&html, ".change .tabset label"));
    assert!(each(&html, "#questions details").len() >= 12, "{:?}", each(&html, "#questions h3"));
    for words in ["Models and pricing", "Docs"] {
        assert!(each(&html, ".top nav a").iter().any(|a| a.contains(words)), "{words}");
    }
    assert_eq!(each(&html, ".top > a:not(.brand)"), ["Sign in", "Get an API key"]);
    let foot =
        ["Sign in", "Models and pricing", "Quickstart", "Docs", "Questions", "Terms", "Privacy", "Contact", "Status"];
    assert_eq!(each(&html, ".foot nav a"), foot);
    set(&service.db, "brand.status_url", json!("")).await;
    assert!(!each(&service.get("/").await.text(), ".foot nav a").contains(&"Status".to_owned()));
}

/// PAR-173: with no model on sale the page says so, and calculates nothing.
#[tokio::test]
async fn par_173_a_shop_without_models_says_so() {
    let service = Plan { models: false, ..Plan::default() }.open().await;
    let page = service.get("/").await;
    let words = plain(&page.text());
    assert_eq!(page.status, 200);
    assert!(words.contains("No models are listed yet."), "{words}");
    assert!(!words.contains("What Rp 100.000 buys") && !words.contains("could not be loaded"), "{words}");
}

/// PAR-177: the points of the terms that a customer has agreed to pay by.
#[tokio::test]
async fn par_177_the_terms_have_their_nine_sections_and_the_rules_about_money() {
    let html = Plan::default().open().await.get("/terms").await.text();
    let heads: Vec<String> =
        each(&html, "main h2").into_iter().filter(|h| h.starts_with(|c: char| c.is_ascii_digit())).collect();
    let numbers: Vec<u32> = heads.iter().map(|h| h.split('.').next().unwrap().parse().unwrap()).collect();
    assert_eq!(numbers, (1..=9).collect::<Vec<_>>(), "{heads:?}");
    let words = plain(&html);
    for rule in [
        "The service is prepaid.",
        "Prices and costs are in rupiah.",
        "You add credit on the page Money",
        "Tripay or Duitku for QRIS, bank transfer and e-wallets, and OxaPay for crypto",
        "You pay exactly the amount shown",
        "We pay the fees of the payment company.",
        "If the right amount still reaches us later, we add the credit.",
        "Credit is not paid out in cash.",
        "put it right as credit on your account",
        "If a payment is reversed after its credit was added",
        "It is not offered in Indonesia.",
        "A request can never take more than the cap of its key allows, or more than your balance.",
        "at least 18 years old",
    ] {
        assert!(words.contains(rule), "{rule}\n{words}");
    }
}

/// PAR-178: everybody who gets data stands in the policy, also those that came with the bot, the programs and our mail.
#[tokio::test]
async fn par_178_the_privacy_policy_names_what_is_stored_and_who_receives_it() {
    let words = plain(&Plan::default().open().await.get("/privacy").await.text());
    for fact in [
        "We do not store the text of your requests or the answers.",
        "Refused requests: how many for each hour",
        "Telegram: your Telegram user id",
        "Conversations in the desktop app and the command line.",
        "The company that sends our e-mails",
        "Tripay or Duitku",
        "OxaPay",
        "Cloudflare",
        "Turnstile",
        "Have I Been Pwned",
        "## 5. Cookies",
        "13 months",
        "Backups of the database",
        "We answer within 3 × 24 hours",
    ] {
        assert!(words.contains(fact), "{fact}\n{words}");
    }
    // Every cookie that exists is in the table.
    for cookie in ["__Host-session", "__Host-pre", "__Host-known", "__Host-flash", "theme", "docs_lang"] {
        assert!(words.contains(cookie), "{cookie}");
    }
}

/// PAR-179: whoever is lost finds two ways on, before a floor without a tile.
#[tokio::test]
async fn par_179_a_missing_page_has_two_ways_on_and_an_empty_floor() {
    let service = Plan::default().open().await;
    let html = service.get("/nothing").await.text();
    assert_eq!(each(&html, "main .actions a"), ["Go to the home page", "See models and prices"]);
    assert_eq!(each(&html, "main .message-floor svg").len(), 1);
    assert_eq!(attribute(&html, "meta[name=robots]", "content").as_deref(), Some("noindex"));
}

/// PAR-180: a link that somebody sends shows the page: absolute addresses, made from the settings.
#[tokio::test]
async fn par_180_a_shared_link_has_a_title_a_text_and_a_picture_under_our_own_address() {
    let service = Plan { site: "https://blance.example", ..Plan::default() }.open().await;
    let html = service.get("/").await.text();
    let of = |name: &str| attribute(&html, &format!("meta[property='og:{name}']"), "content").unwrap_or_default();
    assert_eq!((of("image"), of("url")), ("https://blance.example/og.png".into(), "https://blance.example/".into()));
    assert!(of("title").contains("BlanceAI") && of("description").len() > 40);
    assert_eq!(attribute(&html, "meta[name='twitter:card']", "content").as_deref(), Some("summary_large_image"));
    assert_eq!(attribute(&html, "link[rel=canonical]", "href").as_deref(), Some("https://blance.example/"));
    for (css, path) in
        [("link[rel=icon]", "/favicon.svg"), ("link[rel=apple-touch-icon]", "/apple-touch-icon.png"), ("x", "/og.png")]
    {
        assert!(css == "x" || attribute(&html, css, "href").as_deref() == Some(path), "{css}");
        assert_eq!(service.get(path).await.status, 200, "{path}");
    }
}

/// PAR-182: the fonts are ours, and a browser asks for them once.
#[tokio::test]
async fn par_182_the_fonts_come_from_us_and_are_kept_for_a_year() {
    let service = Plan::default().open().await;
    let html = service.get("/").await.text();
    let css = attribute(&html, "link[rel=stylesheet][href*='/assets/ui.']", "href").unwrap();
    let css = service.get(&css).await.text();
    let fonts: Vec<&str> = css.split("url(").skip(1).map(|t| t.split(')').next().unwrap().trim_matches('"')).collect();
    let fonts: Vec<&&str> = fonts.iter().filter(|address| address.ends_with(".woff2")).collect();
    assert!(fonts.len() >= 2 && css.contains("font-display"), "{fonts:?}");
    for font in fonts {
        assert!(font.starts_with("/assets/"), "{font}");
        let answer = service.get(font).await;
        assert_eq!(answer.status, 200, "{font}");
        assert_eq!(answer.header("cache-control"), "public, max-age=31536000, immutable", "{font}");
    }
}

/// PAR-183, PAR-184: every page of the docs, each with its sentence, its day, its contents and its neighbours.
#[tokio::test]
async fn par_183_the_docs_are_twenty_pages_that_lead_from_one_to_the_next() {
    let service = Plan::default().open().await;
    let names = [
        "Introduction",
        "Quickstart",
        "Authentication and keys",
        "SDKs and compatibility",
        "Coding tools",
        "Models and pricing",
        "Chat completions",
        "Messages",
        "Responses",
        "Embeddings",
        "Streaming",
        "Errors",
        "Limits and timeouts",
        "Billing and credit",
        "Command line",
        "Desktop app",
        "Telegram bot",
        "Account API",
        "Changelog",
        "Support",
    ];
    let mut path = "/docs/".to_owned();
    let mut seen = Vec::new();
    let mut before: Option<String> = None;
    loop {
        let html = service.get(&path).await.text();
        let name = each(&html, "main h1").pop().unwrap();
        assert!(each(&html, "main .lead").first().is_some_and(|words| words.len() > 30), "{path} has a sentence");
        assert!(each(&html, "main time").iter().any(|day| day.contains(" 20")), "{path} has a day");
        assert_eq!(attribute(&html, "a[rel=prev]", "href"), before, "{path}");
        assert_eq!(each(&html, ".docs-pages a[aria-current=page]"), [name.as_str()], "{path}: {name}");
        let heads = each(&html, "main h2[id]").len();
        let contents = each(&html, "[aria-label='On this page'] a").len();
        assert!(heads <= 2 || contents >= heads, "{path}: {heads} parts, {contents} in the contents");
        seen.push(name);
        let Some(next) = attribute(&html, "a[rel=next]", "href") else { break };
        before = Some(std::mem::replace(&mut path, next));
    }
    let mut missing: Vec<&str> = names.into_iter().filter(|name| !seen.iter().any(|s| s == name)).collect();
    missing.sort_unstable();
    assert_eq!((missing, seen.len()), (Vec::new(), 20), "{seen:?}");
}

/// PAR-189, PAR-197: the amounts on the page Billing are those that Money asks for.
#[tokio::test]
async fn par_189_the_limits_of_payments_on_the_docs_are_those_of_the_settings() {
    let service = Plan::default().open().await;
    let words = plain(&service.get("/docs/billing").await.text());
    for amount in ["Rp 20.000", "Rp 5.000.000", "Rp 10.000.000", "Rp 50.000"] {
        assert!(words.contains(amount), "{amount}\n{words}");
    }
    for (key, value) in [("pay.min_idr", 23_000), ("pay.max_idr", 4_321_000), ("pay.daily_idr", 8_765_000)] {
        set(&service.db, key, json!(value)).await;
    }
    let words = plain(&service.get("/docs/billing").await.text());
    for amount in ["Rp 23.000", "Rp 4.321.000", "Rp 8.765.000"] {
        assert!(words.contains(amount), "{amount}\n{words}");
    }
    assert!(!words.contains("Rp 10.000.000"), "{words}");
}

/// PAR-190, PAR-191: both lists for programs name every page, and both and the search are made from the pages themselves.
#[tokio::test]
async fn par_190_the_lists_for_programs_and_the_search_know_every_page() {
    let service = Plan::default().open().await;
    let docs = service.get("/docs/llms.txt").await;
    let root = service.get("/llms.txt").await;
    for list in [&docs, &root] {
        assert_eq!(list.status, 200);
        assert!(list.header("content-type").starts_with("text/plain"), "{}", list.header("content-type"));
    }
    let menu = service.get("/docs/").await.text();
    let page = Html::parse_document(&menu);
    let links = Selector::parse("nav a[href^='/docs/']").unwrap();
    let mut pages: Vec<(String, String)> = page
        .select(&links)
        .filter(|a| !a.attr("href").unwrap().contains(['#', '?']))
        .map(|a| (a.attr("href").unwrap().to_owned(), a.text().collect::<String>().trim().to_owned()))
        .filter(|(href, _)| *href != "/docs/")
        .collect();
    drop(page);
    pages.sort();
    pages.dedup_by(|a, b| a.0 == b.0);
    assert!(pages.len() >= 19, "{pages:?}");
    for (href, name) in &pages {
        for list in [&docs, &root] {
            assert!(list.text().contains(&format!("http://localhost:4000{href}")), "{href} is not in a list");
        }
        let query: String = url::form_urlencoded::byte_serialize(name.as_bytes()).collect();
        let found = service.get(&format!("/docs/search?list=1&q={query}")).await.text();
        assert!(found.contains(&format!("href=\"{href}")), "the search for {name} does not find {href}");
    }
}
