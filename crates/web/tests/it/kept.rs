//! What people could do before the console was rebuilt and no other test names: the frame, Home, keys, requests, Money.

use std::collections::BTreeSet;
use std::time::Duration;

use axum::http::Method;
use blance_money::{Micros, Usage};
use blance_testkit::Played;
use scraper::{Html, Selector};
use serde_json::json;

use crate::stage::people::wib;
use crate::stage::{Agent, Got, Plan, Stage};

const RP: fn(i64) -> Micros = Micros::rupiah;

/// The text of every element that matches, with plain spaces.
fn each(page: &Got, selector: &str) -> Vec<String> {
    let html = Html::parse_document(&page.body);
    let words = |text: String| text.replace('\u{a0}', " ").split_whitespace().collect::<Vec<_>>().join(" ");
    html.select(&Selector::parse(selector).unwrap()).map(|e| words(e.text().collect())).collect()
}

/// The addresses in the console that a page leads to, without what follows `?` or `#`.
fn ways(page: &Got) -> BTreeSet<String> {
    let html = Html::parse_document(&page.body);
    let here = Selector::parse("a[href^='/']").unwrap();
    html.select(&here)
        .filter_map(|a| a.attr("href"))
        .map(|href| href.split(['?', '#']).next().unwrap().to_owned())
        .collect()
}

/// Every page of the console that has an address of its own, without an id in it.
fn console() -> Vec<String> {
    let pages = blance_web::pages();
    let of = pages.list().iter().filter(|(method, _)| *method == Method::GET).map(|(_, path)| (*path).to_owned());
    // The live stream, parts of pages and a download are no pages; the first address is asked for before the console opens.
    let no_page = ["/app/live", "/app/account/export.zip", "/app/email"];
    of.filter(|path| path.starts_with("/app") && !path.contains('{') && !no_page.contains(&path.as_str())).collect()
}

/// PAR-001
#[tokio::test]
async fn par_001_every_page_is_two_steps_from_home() {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    let home = agent.get("/app").await;
    let first = ways(&home);
    let mut reached = first.clone();
    for path in first.iter().filter(|path| path.starts_with("/app")) {
        reached.extend(ways(&agent.get(path).await));
    }
    let missing: Vec<_> = console().into_iter().filter(|path| !reached.contains(path)).collect();
    assert_eq!(missing, Vec::<String>::new());
    assert!(first.contains("/docs/"));
    assert_eq!(home.attr(".foot a[href^=mailto]", "href").as_deref(), Some("mailto:help@example.com"));
    assert_eq!(home.count(".foot form[action='/logout'] button"), 1);
}

/// PAR-018: nothing of the console is found by a search engine, and the one page that needs scripts says so.
#[tokio::test]
async fn par_018_no_console_page_is_for_search_engines_and_try_says_that_it_needs_scripts() {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    let pages = console();
    assert!(pages.len() >= 18, "{pages:?}");
    for path in pages {
        let page = agent.get(&path).await;
        assert_eq!((page.status, page.header("x-robots-tag")), (200, "noindex"), "{path}");
        assert_eq!(page.attr("meta[name=robots]", "content").as_deref(), Some("noindex"), "{path}");
        let says = page.text("noscript");
        assert_eq!(says.contains("This page needs JavaScript"), path == "/app/build/try", "{path}: {says}");
    }
}

/// PAR-016: the server knows the theme before the first byte, also on the page for signing in.
#[tokio::test]
async fn par_016_the_theme_stands_in_the_page_itself_and_stays_in_the_browser() {
    let stage = Stage::open().await;
    stage.customer("budi").await;
    let mut agent = stage.agent_of("budi").await;
    for (chosen, shown) in [("dark", Some("dark")), ("light", Some("light")), ("system", None)] {
        agent.get("/app/account").await;
        let got = agent.send("/app/account/theme", &[("theme", chosen)]).await;
        agent.follow(got).await;
        assert_eq!(agent.get("/app").await.attr("html", "data-theme").as_deref(), shown);
        // The same browser without its session.
        let mut left = agent.clone();
        left.cookies.remove("__Host-session");
        assert_eq!(left.get("/login").await.attr("html", "data-theme").as_deref(), shown, "{chosen}");
    }
}

/// PAR-017: half past one at night in Jayapura is half past eleven of the day before in Jakarta.
#[tokio::test]
async fn par_017_every_day_of_the_console_is_a_day_in_the_zone_of_the_account() {
    let stage = Stage::open().await;
    stage.db.clock.set(wib("2026-12-20T10:00:00"));
    let provider = stage.db.provider("Example", "https://ai.example.com", "secret").await;
    let model = stage.db.model("example-large", provider).await;
    let mut agents = Vec::new();
    for (name, zone) in [("wayan", "Asia/Jayapura"), ("budi", "Asia/Jakarta")] {
        let buyer = stage.db.customer_with(name, |new| (new.zone, new.credit) = (zone.to_owned(), RP(50_000))).await;
        stage.give_password(buyer.user).await;
        stage.accept_terms(buyer.user).await;
        let key = stage.db.key(&buyer).await;
        let usage = Usage { output: 700, ..Usage::default() };
        stage.db.play(vec![Played::ok(wib("2026-12-22T23:30:00"), &key, &model, usage, RP(700))]).await;
        agents.push((name, buyer, key));
    }
    stage.db.clock.set(wib("2026-12-23T00:30:00"));
    for ((name, _, key), (zone, day, head, time)) in agents.iter().zip([
        ("WIT", "2026-12-23", "Today, Wed 23 Dec", "01:30:"),
        ("WIB", "2026-12-22", "Yesterday, Tue 22 Dec", "23:30:"),
    ]) {
        let mut agent = stage.agent_of(name).await;
        let page = agent.get("/app/requests").await;
        assert_eq!(each(&page, ".requests-list h2").last().map(String::as_str), Some(head), "{name}");
        assert!(
            page.says(".requests-list li time").starts_with(time),
            "{name}: {}",
            page.says(".requests-list li time")
        );
        assert_eq!(page.words().matches(zone).count(), 1, "the zone is named once: {}", page.words());
        for (asked, rows) in
            [("2026-12-22", usize::from(day == "2026-12-22")), ("2026-12-23", usize::from(day == "2026-12-23"))]
        {
            let page = agent.get(&format!("/app/requests?day={asked}")).await;
            assert_eq!(page.count(".requests-list li time"), rows, "{name}, {asked}");
        }
        // The columns of a key and the lines of the statement agree.
        let page = agent.get(&format!("/app/keys/{}", key.id)).await;
        assert_eq!(page.says(".days a:not([href$='2026-12-24']) b:not(.quiet)"), "700");
        assert_eq!(page.count(&format!(".days a[href*='day={day}'] b:not(.quiet)")), 1, "{name}");
        let page = agent.get("/app/money").await;
        assert_eq!(page.count(&format!(".statement a[href$='day={day}']")), 1, "{name}: {}", page.says(".statement"));
    }
}

/// PAR-037
#[tokio::test]
async fn par_037_home_leads_to_adding_credit_and_to_a_top_up_code() {
    let stage = Stage::with_sample().await;
    stage.customer("budi").await;
    stage.zero().await;
    for name in ["budi", "zero"] {
        let mut agent = stage.agent_of(name).await;
        let page = agent.get("/app").await;
        let code = page.attr("main a[href$='#code']", "href").unwrap_or_else(|| panic!("{name}: {}", page.words()));
        assert_eq!(page.text(&format!("main a[href='{code}']")), "I have a top-up code", "{name}");
        assert_eq!(agent.get(&code).await.count("form#code [name=code]"), 1);
        assert!(page.count("main a[href^='/app/money']") >= 2, "{name}");
    }
}

/// PAR-038: the spending of a key by day, 7 or 30 days, with the days on which it spent nothing.
#[tokio::test]
async fn par_038_a_key_shows_every_day_of_a_week_or_a_month() {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    let staging = stage.sample.as_ref().unwrap().staging.id;
    let page = agent.get(&format!("/app/keys/{staging}")).await;
    assert_eq!(page.count(".days li"), 7);
    let amounts = each(&page, ".days b");
    assert_eq!(amounts.len(), 7, "every day says its amount: {amounts:?}");
    let sum = |amounts: &[String]| -> i64 { amounts.iter().map(|a| a.replace('.', "").parse::<i64>().unwrap()).sum() };
    let head = page.says("#days-head");
    let spent = head.strip_prefix("Rp ").and_then(|head| head.split_once(" since ")).unwrap().0;
    let spent: i64 = spent.replace('.', "").parse().unwrap();
    assert!((sum(&amounts) - spent).abs() <= 7, "{amounts:?} are {}", page.says("#days-head"));
    // Every column is a link with its day; the last one is today.
    assert_eq!(each(&page, ".days a span").last().map(String::as_str), Some("Today"));
    assert_eq!(page.count(&format!(".days a[href*='day=2026-12-'][href*='key={staging}']")), 7);
    assert_eq!(page.count(".days-table tbody tr"), 7, "the same as a table (PAR-039)");
    let page = agent.get(&format!("/app/keys/{staging}?days=30")).await;
    assert_eq!((page.count(".days li"), page.count(".days-table tbody tr")), (30, 30));
    assert!(each(&page, ".days-table td").iter().any(|amount| amount == "Rp 0"), "days without spending are there");
    assert_eq!(page.count(".days b"), 1, "of a month only the largest day says its amount");
}

/// PAR-040
#[tokio::test]
async fn par_040_all_requests_of_all_time_with_their_cost() {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    let page = agent.get("/app/requests?days=all").await;
    let user = stage.sample.as_ref().unwrap().rina.user.0;
    let cost: i64 = stage.db.one(format!("SELECT sum(cost) FROM requests WHERE user_id = {user}")).await;
    let ran: i64 = stage.db.one(format!("SELECT count(*) FROM requests WHERE user_id = {user}")).await;
    let refused: i64 = stage.db.one(format!("SELECT sum(count) FROM refusals WHERE user_id = {user}")).await;
    let count = blance_money::text::count(u64::try_from(ran + refused).unwrap());
    assert!(page.says("h1").starts_with(&format!("{count} requests in all.")), "{}", page.says("h1"));
    let cost = blance_money::text::rupiah(Micros::new(cost)).replace('\u{a0}', " ");
    assert!(page.says(".requests-sum").ends_with(&format!(", {cost}.")), "{} {cost}", page.says(".requests-sum"));
}

/// PAR-042: six models stand there, of more only the five dearest and one line for the rest.
#[tokio::test]
async fn par_042_spending_by_model_ends_with_the_other_models() {
    let stage = Stage::open().await;
    let budi = stage.customer("budi").await;
    stage.db.credit(budi.user, RP(500_000)).await;
    let key = stage.db.key(&budi).await;
    let provider = stage.db.provider("Example", "https://ai.example.com", "secret").await;
    let mut agent = stage.agent_of("budi").await;
    for n in 1..=8 {
        let model = stage.db.model(&format!("m-{n}"), provider).await;
        stage.db.request(&key, &model, 100 * n).await;
        let page = agent.get("/app").await;
        let names = each(&page, ".home-models code");
        let amounts = each(&page, ".home-models li b");
        if n <= 6 {
            assert_eq!((names.len(), names[0].as_str()), (usize::try_from(n).unwrap(), format!("m-{n}").as_str()));
        } else {
            assert_eq!(names.len(), 6);
            assert_eq!(names[5], format!("{} other models", n - 5));
            // The cheapest ones are 100, 200 and, of eight, 300.
            assert_eq!(amounts[5], if n == 7 { "Rp 300" } else { "Rp 600" });
        }
    }
}

/// PAR-043, PAR-045: what a request cost is one click away from Home.
#[tokio::test]
async fn par_043_each_finished_request_on_home_opens_its_receipt() {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    let page = agent.get("/app").await;
    let html = Html::parse_document(&page.body);
    let links: Vec<String> = html
        .select(&Selector::parse("#finished li > a").unwrap())
        .map(|a| a.attr("href").unwrap().to_owned())
        .collect();
    drop(html);
    assert_eq!(links.len(), 8);
    for link in links {
        let id = link.strip_prefix("/app/requests/").unwrap();
        assert!(agent.get(&link).await.says(".detail .facts").contains(id), "{link}");
    }
}

/// PAR-045, PAR-049, PAR-060: a row says everything about a key that somebody asks when it stops working.
#[tokio::test]
async fn par_045_a_row_of_the_list_says_everything_about_a_key() {
    let stage = Stage::with_sample().await;
    let sample = stage.sample.as_ref().unwrap();
    let mut agent = stage.agent_of("rina").await;
    let id = sample.my_app.id;
    let limits = "UPDATE api_keys SET models = '[\"gpt-5-mini\"]', ip_nets = '[\"203.0.113.7/32\"]', expires_at = ";
    let end = wib("2027-01-01T00:00:00").get();
    stage.db.sql(format!("{limits}{end} WHERE id = {}", sample.my_app.row.0)).await;
    let page = agent.get("/app/keys?key=").await;
    let row = |part: &str| page.says(&format!("[id='{id}'] {part}"));
    assert_eq!(row("h2"), "my-app");
    let shown = row(".key-name code");
    let secret = sample.my_app.secret.expose();
    assert_eq!(shown, format!("{}…{}", &secret[..11], &secret[secret.len() - 4..]), "never the whole key");
    assert!(!page.body.contains(secret.as_str()));
    assert_eq!(row(".state"), "Working");
    assert_eq!(row(".key-left"), "Rp 16.170 left of Rp 16.300");
    assert!(row(".key-cap").contains("Last used on 12 Dec."), "{}", row(".key-cap"));
    assert!(row(".key-cap").contains("Only 1 model, 1 address, until 31 Dec 2026."), "{}", row(".key-cap"));
    // The strip beside the numbers says them too.
    let strip = page.attr(&format!("[id='{id}'] .key-cap svg"), "aria-label");
    let strip = strip.or_else(|| Some(row(".key-cap svg title"))).unwrap().replace('\u{a0}', " ");
    assert_eq!(strip, "Rp 130 of Rp 16.300 spent");
    let unused = page.says(&format!("[id='{}']", sample.analytics.id));
    assert!(unused.contains("Not used yet") && unused.contains("No request yet."), "{unused}");
}

/// PAR-046, PAR-047, PAR-048: the first state that holds, with its sentence and the one thing to do.
#[tokio::test]
async fn par_046_every_state_of_a_key_has_its_word_its_sentence_and_its_repair() {
    let stage = Stage::open().await;
    let budi = stage.customer("budi").await;
    stage.db.credit(budi.user, RP(500_000)).await;
    let key = stage.db.key(&budi).await;
    let mut agent = stage.agent_of("budi").await;
    let page = format!("/app/keys/{}", key.id);
    let past = wib("2026-12-01T00:00:00").get();
    // Everything that is wrong at once, and then one thing less in every step. The cap is Rp 50.000.
    for (set, word, says, act) in [
        (
            format!("state = 'blocked', state_by = 'operator', expires_at = {past}, spent = cap"),
            "Stopped by us",
            "Its requests have been refused",
            "Contact support",
        ),
        ("state = 'paused', state_by = 'customer'".to_owned(), "Paused by you", "Requests are refused", "Raise"),
        (
            "state = 'active', state_by = NULL".to_owned(),
            "Expired",
            "Requests are refused until you set a new date.",
            "Set a new date",
        ),
        ("expires_at = NULL".to_owned(), "Stopped at its cap", "", "Raise"),
        ("spent = 40000000000".to_owned(), "Near its cap", "", "Raise"),
        ("spent = 39999999999".to_owned(), "Working", "", "Raise"),
        ("spent = 0, spent_ever = 0".to_owned(), "Not used yet", "It waits for its first request.", "Raise"),
    ] {
        let spent = if set.contains("spent =") && !set.contains("spent_ever") {
            ", spent_ever = 50000000000, last_used_at = created_at"
        } else if set.contains("spent_ever") {
            ", last_used_at = NULL"
        } else {
            ""
        };
        stage.db.sql(format!("UPDATE api_keys SET {set}{spent} WHERE id = {}", key.row.0)).await;
        let list = agent.get("/app/keys").await;
        assert_eq!(list.says(".key-row:not(.is-credit) .state"), word, "{set}");
        assert!(list.says(".key-row:not(.is-credit) .key-acts").contains(act), "{set}: {}", list.says(".key-acts"));
        let lead = agent.get(&page).await.says(".key-lead");
        assert!(lead.starts_with(&format!("{word}.")) && lead.contains(says), "{set}: {lead}");
    }
    // The menu of before is the page of the key.
    let page = agent.get(&page).await;
    for (what, there) in [
        ("form[action$='/reveal'] button", "Reveal"),
        ("a[href$='/raise']", "Raise the cap"),
        ("a[href$='/edit']", "Change"),
        ("a[href$='/delete']", "Delete"),
    ] {
        assert!(
            page.says(&format!("main {what}")).starts_with(there),
            "{what}: {}",
            page.says(&format!("main {what}"))
        );
    }
    assert_eq!(page.count("form[action$='/pause']"), 1);
}

/// PAR-065: the newest first, twenty-five on a page, every day with its sum.
#[tokio::test]
async fn par_065_the_list_begins_with_the_newest_and_names_the_sum_of_every_day() {
    let stage = Stage::open().await;
    let budi = stage.customer("budi").await;
    stage.db.credit(budi.user, RP(500_000)).await;
    let key = stage.db.key(&budi).await;
    let provider = stage.db.provider("Example", "https://ai.example.com", "secret").await;
    let model = stage.db.model("example-large", provider).await;
    for n in 0..60 {
        if n == 50 {
            stage.db.later(Duration::from_secs(86_400));
        }
        stage.db.later(Duration::from_secs(1));
        stage.db.request(&key, &model, 100 + n).await;
    }
    let mut agent = stage.agent_of("budi").await;
    let page = agent.get("/app/requests").await;
    assert_eq!(each(&page, ".requests-list section:not(.live-part) h2").len(), 2);
    let times = each(&page, ".requests-list li time");
    assert_eq!(times.len(), 25);
    assert!(times[..10].is_sorted_by(|a, b| a > b), "{times:?}");
    assert!(times.iter().all(|time| time.len() == 8), "with their seconds: {times:?}");
    let row = page.says(".requests-list li a");
    for part in ["my-app", "example-large", "out", "Rp 159"] {
        assert!(row.contains(part), "{part} in {row}");
    }
    // 150 to 159 and 100 to 149: the sum of a day counts the rows of the next page too.
    let sums = each(&page, ".requests-list .head p");
    assert!(
        sums.iter().any(|sum| sum.contains("Rp 1.545")) && sums.iter().any(|sum| sum.contains("Rp 6.225")),
        "{sums:?}"
    );
    let next = agent.get(&page.attr(".pages a[rel=next]", "href").unwrap()).await;
    assert_eq!(next.count(".requests-list li time"), 25);
}

/// PAR-070
#[tokio::test]
async fn par_070_an_empty_list_says_why_and_what_to_do() {
    let stage = Stage::with_sample().await;
    stage.customer("budi").await;
    let mut budi = stage.agent_of("budi").await;
    let page = budi.get("/app/requests").await;
    assert_eq!(page.says("h1"), "No requests yet.");
    assert_eq!(page.attr("main .actions a", "href").as_deref(), Some("/app/build"));
    let mut rina = stage.agent_of("rina").await;
    let unused = stage.sample.as_ref().unwrap().analytics.id;
    let page = rina.get(&format!("/app/requests?key={unused}&days=30")).await;
    assert_eq!(page.count(".requests-list li time"), 0);
    assert!(page.says(".empty").contains("No such request in 30 days."), "{}", page.says(".empty"));
    // A key that was never used has none in all time either, and from there the way leads to every request.
    let all = page.attr(".empty a", "href").unwrap();
    assert_eq!((page.says(".empty a").as_str(), all.contains("days=all")), ("Show all time", true));
    let page = rina.get(&all).await;
    assert_eq!(page.says(".empty a"), "Show every request");
    let every = page.attr(".empty a", "href").unwrap();
    assert!(rina.get(&every).await.count(".requests-list li time") > 0, "{every}");
    // Weeks later nothing is in the last 7 days, and all time is one click away.
    stage.db.later(Duration::from_secs(20 * 86_400));
    let mut rina = stage.agent_of("rina").await;
    let page = rina.get("/app/requests").await;
    assert_eq!(page.count(".requests-list section:not(.live-part) li"), 0);
    let all = page.attr(".empty a", "href");
    assert_eq!(
        (page.says(".empty"), all.as_deref()),
        ("No request this week.Show all time".into(), Some("/app/requests?days=all"))
    );
}

/// PAR-072: the filter knows the key, not its name.
#[tokio::test]
async fn par_072_keys_with_one_name_stay_apart_and_a_renamed_key_stays_whole() {
    let stage = Stage::open().await;
    let budi = stage.customer("budi").await;
    stage.db.credit(budi.user, RP(500_000)).await;
    let (one, two) = (stage.db.key(&budi).await, stage.db.key(&budi).await);
    let provider = stage.db.provider("Example", "https://ai.example.com", "secret").await;
    let model = stage.db.model("example-large", provider).await;
    stage.db.request(&one, &model, 111).await;
    stage.db.request(&two, &model, 222).await;
    stage.db.sql(format!("UPDATE api_keys SET name = 'renamed' WHERE id = {}", one.row.0)).await;
    stage.db.request(&one, &model, 333).await;
    let mut agent = stage.agent_of("budi").await;
    for (key, rows, sum) in [(&one, 2, "Rp 444"), (&two, 1, "Rp 222")] {
        let page = agent.get(&format!("/app/requests?key={}", key.id)).await;
        assert_eq!(page.count(".requests-list li time"), rows);
        assert!(page.says(".requests-sum").contains(sum), "{}", page.says(".requests-sum"));
    }
}

/// PAR-074, PAR-075: the page Money says how long the credit lasts, offers the amounts of the settings and any other one.
#[tokio::test]
async fn par_074_money_says_how_long_credit_lasts_and_offers_the_amounts_of_the_settings() {
    let stage = Stage::with_sample().await;
    stage.db.sql("UPDATE orders SET state = 'cancelled' WHERE state = 'pending'").await;
    let mut agent = stage.agent_of("rina").await;
    let page = agent.get("/app/money").await;
    assert_eq!(page.says(".adding-now"), "Rp 202.268 there now, to Wednesday 30 December");
    assert!(page.says("h1").contains("Rp 100.000 more lasts to Sunday 3 January."), "{}", page.says("h1"));
    assert!(page.says(".pay").contains("The date uses this week’s pace, Rp 26.886 a day."));
    let amounts = each(&page, ".amount:not(.is-own) b");
    assert_eq!(amounts, ["Rp 50.000", "Rp 100.000", "Rp 250.000", "Rp 500.000"]);
    assert_eq!(page.says(".own-limits"), "From Rp 20.000 to Rp 5.000.000.");
    stage.set("pay.packs_idr", json!([30_000, 60_000])).await;
    stage.set("pay.min_idr", json!(25_000)).await;
    let page = agent.get("/app/money").await;
    assert_eq!(each(&page, ".amount:not(.is-own) b"), ["Rp 30.000", "Rp 60.000"]);
    assert_eq!(page.says(".own-limits"), "From Rp 25.000 to Rp 5.000.000.");
}

/// PAR-076, PAR-077, PAR-078: banks, wallets and shops in groups; crypto only where it is allowed; an address and a phone
/// number only when they are missing.
#[tokio::test]
async fn par_076_ways_to_pay_stand_in_groups_and_ask_only_for_what_is_missing() {
    let stage = Stage::open().await;
    stage.customer("budi").await;
    let mut agent = stage.agent_of("budi").await;
    let page = agent.get("/app/money").await;
    let groups = each(&page, ".method-group legend");
    for group in ["Bank transfer", "E-wallet"] {
        assert!(groups.iter().any(|name| name == group), "{groups:?}");
    }
    assert!(!groups.iter().any(|name| name.contains("rypto")), "{groups:?}");
    assert_eq!(page.count("input[name=method][checked]"), 1);
    assert_eq!(page.count(".methods img"), 0, "no picture from the payment company");
    assert_eq!(page.count("[name=email]"), 0, "the address of the account is used");
    assert_eq!(page.count("input.wants-phone[value=OVO]"), 1);
    assert_eq!(page.count("input.wants-phone"), 1, "nobody else asks for a phone number");
    // What was chosen is still chosen when the amount was wrong.
    let got = agent.send("/app/money", &[("amount", "own"), ("own", "5.000"), ("method", "BNIVA")]).await;
    assert_eq!(got.attr("input[name=method][checked]", "value").as_deref(), Some("BNIVA"));
    agent.headers.push(("cf-ipcountry", "SG".to_owned()));
    let groups = each(&agent.get("/app/money").await, ".method-group legend");
    assert!(groups.iter().any(|name| name.contains("rypto")), "{groups:?}");
    // Without a confirmed address, which the payment company needs, the form asks for one.
    stage.db.sql("UPDATE users SET email_verified_at = NULL, email_enc = NULL, email_key = NULL").await;
    let page = agent.get("/app/money").await;
    assert_eq!((page.status, page.count("[name=email]")), (200, 1), "{}", page.words());
}

/// PAR-090: without online payment the list is there only for somebody who has paid.
#[tokio::test]
async fn par_090_without_online_payment_old_payments_are_listed_and_none_is_not_mentioned() {
    let stage = Plan { payments: false, ..Plan::default() }.open().await;
    let paid = stage.customer("rina").await;
    stage.customer("budi").await;
    let id = stage.db.order_with(&paid, |new| new.state = "expired").await;
    let page = stage.agent_of("rina").await.get("/app/money").await;
    let row = page.says(".payment-row");
    assert!(row.contains("Rp") && row.contains("Expired"), "{row}");
    assert_eq!(page.attr(".payment-row a, a.payment-row", "href"), Some(format!("/app/money/{id}")));
    let page = stage.agent_of("budi").await.get("/app/money").await;
    assert_eq!(page.says("#payments-head"), "Redeem a code", "{}", page.words());
    assert!(!page.words().contains("No payment yet"), "{}", page.words());
    assert_eq!(page.count("form#code"), 1, "a code can still be redeemed");
}

/// PAR-106: a form can always be sent; what is wrong is said afterwards, at its field.
#[tokio::test]
async fn par_106_no_button_waits_for_a_right_form() {
    async fn look(agent: &mut Agent, path: &str) {
        let page = agent.get(path).await;
        assert_eq!(page.count("button[disabled], input[disabled]"), 0, "{path}");
    }
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    let batch = stage.sample.as_ref().unwrap().batch.id;
    for path in console().into_iter().chain([format!("/app/keys/{batch}/raise"), format!("/app/keys/{batch}/edit")]) {
        look(&mut agent, &path).await;
    }
    for path in ["/login", "/signup", "/forgot"] {
        look(&mut stage.agent(), path).await;
    }
    // The first wrong field has the focus, and only that one.
    agent.get("/app/keys/new").await;
    let page = agent.send("/app/keys/new", &[("name", ""), ("cap", "own"), ("own", "")]).await;
    assert_eq!((page.status, page.error("name").as_str()), (422, "Give the key a name."));
    assert!(!page.error("own").is_empty());
    let html = Html::parse_document(&page.body);
    let first = html.select(&Selector::parse("[autofocus]").unwrap()).next().and_then(|e| e.attr("id"));
    assert_eq!(first, Some("name"), "a browser gives the focus to the first one");
}

/// PAR-008, PAR-352: one label for buying in the whole console. Without online payment nothing says "Add credit", not even
/// beside a request that was refused for want of it.
#[tokio::test]
async fn par_352_buying_has_one_label_on_every_page() {
    for (payments, says, never) in
        [(true, "Add credit", "Contact us to buy credit"), (false, "Contact us to buy credit", "Add credit")]
    {
        let stage = Plan { sample: true, payments, ..Plan::default() }.open().await;
        stage.zero().await;
        let mut agent = stage.agent_of("zero").await;
        let mut said = 0;
        for path in console().into_iter().chain(["/app/requests?state=failed".to_owned()]) {
            let words = agent.get(&path).await.words();
            assert!(!words.contains(never), "{path}: {words}");
            said += words.matches(says).count();
        }
        assert!(said > 15, "{says} {said}");
    }
}
