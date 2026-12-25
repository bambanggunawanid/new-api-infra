//! The list of requests in every state: what runs, what failed, and that all numbers of a page are about the same requests.

use std::collections::HashSet;

use blance_common::Ms;
use blance_money::{Micros, Usage};
use blance_shapes::Code;
use blance_testkit::{Buyer, NewRefusals, Played, TestKey, TestModel};

use crate::stage::{Got, Stage};

const RP: fn(i64) -> Micros = Micros::rupiah;

async fn shop() -> (Stage, TestKey, TestModel, Buyer) {
    let stage = Stage::open().await;
    let budi = stage.customer("budi").await;
    stage.db.credit(budi.user, RP(500_000)).await;
    let key = stage.db.key_with(&budi, |new| new.cap = RP(400_000)).await;
    let provider = stage.db.provider("Example", "https://ai.example.com", "secret").await;
    let model = stage.db.model("example-large", provider).await;
    (stage, key, model, budi)
}

/// The ids of the rows of a page: running ones and those that ended.
fn rows(page: &Got) -> Vec<String> {
    let html = scraper::Html::parse_document(&page.body);
    let selector = scraper::Selector::parse(".requests-list li[id]").unwrap();
    html.select(&selector).map(|row| row.attr("id").unwrap()[4..].to_owned()).collect()
}

#[tokio::test]
async fn every_request_is_found_once_however_many_run() {
    let (stage, key, model, _) = shop().await;
    for _ in 0..30 {
        stage.db.request(&key, &model, 10).await;
    }
    for _ in 0..30 {
        stage.db.hold(&key, &model, 100).await;
    }
    let mut agent = stage.agent_of("budi").await;
    let page = agent.get("/app/requests").await;
    assert_eq!(page.says("h1"), "60 requests this week. 30 running.");
    assert_eq!(
        (page.count("#running > li"), page.count("#finished > li")),
        (8, 25),
        "a whole page of those that ended"
    );
    assert_eq!(page.says("#running-more"), "22 more, Rp 2.200 held");
    let all = agent.get(&page.attr("#running-more a", "href").unwrap()).await;
    assert_eq!((all.says("h1"), all.count("#running > li")), ("30 requests are running.".to_owned(), 30));
    assert_eq!((all.count(".empty"), all.count(".sky")), (0, 0), "no empty box and no drawing of what has ended");

    let mut seen: HashSet<String> = rows(&all).into_iter().collect();
    let mut next = Some("/app/requests".to_owned());
    while let Some(address) = next {
        let page = agent.get(&address).await;
        assert!(page.count(".requests-list li[id]") > 0, "{address} is blank");
        let ended = rows(&page);
        let running = page.count("#running > li");
        for id in &ended[running..] {
            assert!(seen.insert(id.clone()), "{id} comes twice");
        }
        next = page.attr(".pages a[rel=next]", "href");
    }
    assert_eq!(seen.len(), 60);
}

#[tokio::test]
async fn the_headline_counts_the_same_things_with_one_request_and_with_many() {
    let (stage, key, model, _) = shop().await;
    let mut agent = stage.agent_of("budi").await;
    stage.db.hold(&key, &model, 100).await;
    stage.db.hold(&key, &model, 100).await;
    let page = agent.get("/app/requests").await;
    assert_eq!(page.says("h1"), "2 requests this week. 2 running.");
    assert_eq!(page.count(".empty"), 0);
    stage.db.request(&key, &model, 10).await;
    assert_eq!(agent.get("/app/requests").await.says("h1"), "3 requests this week. 2 running.");
    let page = agent.get("/app/requests?state=ok").await;
    assert_eq!(page.says("h1"), "1 request finished this week.");
    let page = agent.get("/app/requests?state=left").await;
    assert_eq!((page.says("h1"), page.count(".empty")), ("No request matches.".to_owned(), 1));
}

#[tokio::test]
async fn par_064_drawing_keys_and_causes_are_those_of_the_filter() {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    let digits =
        |text: &str| -> u64 { text.chars().filter(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0) };
    for filter in ["", "?state=failed", "?state=refused", "?state=ok", "?state=refused&model=gpt-5-mini", "?state=cut"]
    {
        let page = agent.get(&format!("/app/requests{filter}")).await;
        let head = page.says("h1");
        let running = if filter.is_empty() { 3 } else { 0 };
        let sum =
            digits(head.split(['.', ' ']).take_while(|part| part.parse::<u64>().is_ok()).collect::<String>().as_str());
        let html = scraper::Html::parse_document(&page.body);
        let all = |selector: &str| -> u64 {
            let selector = scraper::Selector::parse(selector).unwrap();
            html.select(&selector).map(|cell| digits(&cell.text().collect::<String>())).sum()
        };
        assert_eq!(all(".sky-keys li:not(.state) b"), sum - running, "{filter}: {head}");
        assert_eq!(all(".sky-days span"), sum - running, "{filter}: {head}");
    }
    let page = agent.get("/app/requests?state=refused").await;
    assert_eq!(
        (page.says("h1").as_str(), page.says(".requests-side h2").as_str()),
        ("22 requests were refused this week.", "Why 22 failed")
    );
    let page = agent.get("/app/requests?state=ok").await;
    assert_eq!(page.count(".causes"), 0, "nothing in this list failed");
    let page = agent.get("/app/requests").await;
    assert_eq!(page.says(".requests-models .head p"), "without the 22 refused");
    let batch = stage.sample.as_ref().unwrap().batch.id;
    let page = agent.get(&format!("/app/keys/{batch}")).await;
    assert!(page.says(".key-models .head").ends_with(", without the 14 refused"), "{}", page.says(".key-models .head"));
}

#[tokio::test]
async fn the_times_of_a_day_never_rise_from_one_row_to_the_next() {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    for address in ["/app/requests", "/app/requests?state=failed"] {
        let page = agent.get(address).await;
        let html = scraper::Html::parse_document(&page.body);
        let day = scraper::Selector::parse(".requests-list section:not(#running-part)").unwrap();
        let time = scraper::Selector::parse("time").unwrap();
        for section in html.select(&day) {
            let times: Vec<&str> = section.select(&time).map(|time| time.attr("datetime").unwrap()).collect();
            assert!(times.windows(2).all(|pair| pair[0] >= pair[1]), "{address}: {times:?}");
        }
        assert!(page.says(".requests-list").contains(" to 16:53:"), "a group says from when to when");
    }
}

#[tokio::test]
async fn a_cause_that_many_keys_share_stands_there_once_and_the_number_is_that_of_the_headline() {
    let (stage, _, _, budi) = shop().await;
    for n in 0..25 {
        let key = stage.db.key_with(&budi, |new| new.name = format!("k{n}")).await;
        let at = vec![stage.db.store.now()];
        let (code, model) = (Code::KeyCap, "example-large".to_owned());
        let new =
            NewRefusals { key: Some(key.row), code, model, at, tokens: None, limit: None, needed: None, left: None };
        stage.db.refusals(budi.user, new).await;
    }
    let page = stage.agent_of("budi").await.get("/app/requests?state=failed").await;
    assert_eq!(page.says("h1"), "25 requests failed this week.");
    assert_eq!((page.says(".requests-side h2"), page.count(".causes > li")), ("Why 25 failed".to_owned(), 1));
    assert_eq!(page.count(".cause-keys a"), 6);
    assert!(page.says(".cause-keys").ends_with("19 with other keys"), "{}", page.says(".cause-keys"));
}

#[tokio::test]
async fn in_a_week_in_which_clocks_change_every_request_stands_at_its_hour() {
    let (stage, key, model, _) = shop().await;
    stage.db.sql("UPDATE users SET time_zone = 'America/New_York', created_at = created_at - 90 * 86400000").await;
    stage.db.sql("UPDATE api_keys SET created_at = created_at - 90 * 86400000").await;
    let at = |text: &str| {
        let usage = Usage { output: 10, ..Usage::default() };
        Played::ok(Ms::parse(text).unwrap(), &key, &model, usage, RP(10))
    };
    // Friday 10:00, Monday 23:00, Tuesday 10:00, Wednesday 11:00. Clocks went back on Sunday, 1 November.
    let asked = ["2026-10-30T14:00:00Z", "2026-11-03T04:00:00Z", "2026-11-03T15:00:00Z", "2026-11-04T16:00:00Z"];
    stage.db.play(asked.into_iter().map(at).collect()).await;
    let page = stage.agent_of("budi").await.get("/app/requests").await;
    let html = scraper::Html::parse_document(&page.body);
    let select = |of: scraper::ElementRef<'_>, what: &str| -> Vec<String> {
        let selector = scraper::Selector::parse(what).unwrap();
        of.select(&selector).map(|e| e.text().collect::<String>().trim().replace('\u{a0}', " ")).collect()
    };
    let days = select(html.root_element(), ".sky-table thead th");
    let row = scraper::Selector::parse(".sky-table tbody tr").unwrap();
    let mut found = Vec::new();
    for row in html.select(&row) {
        let hour = select(row, "th").remove(0);
        for (n, cell) in select(row, "td").iter().enumerate().filter(|(_, cell)| !cell.is_empty()) {
            found.push(format!("{} {hour} {cell}", days[n + 1]));
        }
    }
    found.sort();
    assert_eq!(found, ["Fri 30 10:00 1", "Mon 2 23:00 1", "Tue 3 10:00 1", "Wed 4 11:00 1"]);
}
