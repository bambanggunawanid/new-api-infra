//! Requests: the list with its filters and one request with its arithmetic. And finding things.

use blance_money::Micros;

use crate::stage::Stage;

#[tokio::test]
async fn par_064_the_sums_are_those_of_exactly_this_filter() {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    let page = agent.get("/app/requests").await;
    assert_eq!(page.says("h1"), "4.405 requests this week. 3 running, 31 failed.");
    assert!(page.says(".requests-sum").ends_with("out, Rp 188.204."), "{}", page.says(".requests-sum"));
    assert!(page.attr("body", "data-live").unwrap().contains("view=parts"));
    let staging = stage.sample.as_ref().unwrap().staging.id;
    let page = agent.get(&format!("/app/requests?key={staging}&days=all")).await;
    assert!(page.says("h1").contains("requests in all."), "{}", page.says("h1"));
    assert!(page.says(".chips").contains("staging"));
    assert!(page.attr("body", "data-live").unwrap().contains("view=whole"), "new rows would not fit the filter");
    let page = agent.get("/app/requests?day=2026-12-21&state=ok").await;
    assert_eq!(page.says(".requests-list h2"), "Mon 21 Dec");
    assert_eq!(page.count(".sky-days li"), 1);
}

/// PAR-073: a page past the end says so.
#[tokio::test]
async fn par_063_pages_go_on_from_the_last_row_and_no_row_comes_twice() {
    let stage = Stage::with_sample().await;
    // Sixty requests of one moment, so that only their numbers tell them apart.
    let budi = stage.customer("budi").await;
    stage.db.credit(budi.user, blance_money::Micros::rupiah(50_000)).await;
    let key = stage.db.key(&budi).await;
    let model = stage.db.model("example-large", stage.sample.as_ref().unwrap().providers[0]).await;
    for _ in 0..60 {
        stage.db.request(&key, &model, 10).await;
    }
    let mut agent = stage.agent_of("rina").await;
    let mut budi = stage.agent_of("budi").await;
    for (agent, filter, wanted) in [(&mut agent, "?state=failed&days=all", (1, 20)), (&mut budi, "", (3, 60))] {
        let mut seen = std::collections::HashSet::new();
        let mut address = format!("/app/requests{filter}");
        let mut pages = 0;
        loop {
            let page = agent.get(&address).await;
            assert_eq!(page.status, 200);
            let rows = page.body.match_indices("<li id=\"re").map(|(at, _)| page.body[at..at + 120].to_owned());
            for row in rows {
                assert!(seen.insert(row.split('"').nth(1).unwrap().to_owned()), "{row}");
            }
            pages += 1;
            match page.attr(".pages a[rel=next]", "href") {
                Some(next) => address = next,
                None => break,
            }
        }
        assert!(pages >= wanted.0 && seen.len() >= wanted.1, "{pages} pages, {} rows", seen.len());
    }
    let page = agent.get("/app/requests?cursor=1000~zzz").await;
    assert!(page.says(".requests-list").contains("There is nothing older."), "{}", page.says(".requests-list"));
}

#[tokio::test]
async fn failures_stand_by_cause_and_each_leads_to_its_repair() {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    let page = agent.get("/app/requests?state=failed").await;
    assert_eq!(page.says(".requests-side h2"), "Why 31 failed");
    let first = page.says(".causes li");
    assert!(first.starts_with("14 Cap reached batch-import"), "{first}");
    let batch = stage.sample.as_ref().unwrap().batch.id;
    assert_eq!(page.attr(".causes li p a", "href"), Some(format!("/app/keys/{batch}/raise")));
    let them = page.attr(".causes li p a + a", "href").unwrap();
    let page = agent.get(&them).await;
    assert_eq!(page.says("h1"), "14 requests failed this week. Cap reached.");
}

/// PAR-002, PAR-069: filters and the opened request stand in the address. PAR-071: a refused request is there, at no cost.
#[tokio::test]
async fn par_068_a_request_opens_beside_the_list_and_on_its_own_page() {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    let page = agent.get("/app/requests?state=failed").await;
    let opened = page.attr(".requests-list li a", "href").unwrap();
    assert!(opened.starts_with("/app/requests?state=failed&open=req_"), "{opened}");
    let page = agent.get(&opened).await;
    let sum = page.says(".detail-sum");
    assert!(sum.starts_with("Refused") && sum.contains("at no cost"), "{sum}");
    assert_eq!(page.attr(".detail-close", "href").as_deref(), Some("/app/requests?state=failed"));
    assert_eq!(page.count("[aria-current=true][data-row]"), 1);
    assert!(page.says(".detail .raise").contains("Raise the cap to"));
    let id = opened.rsplit('=').next().unwrap();
    let page = agent.get(&format!("/app/requests/{id}")).await;
    assert!(
        page.says(".detail-says").starts_with("The key batch-import has spent its cap."),
        "{}",
        page.says(".detail")
    );
    let copy = page.attr(".detail-note + .actions button", "data-copy").unwrap();
    assert!(copy.contains(id) && copy.contains("api_key_spend_limit_exceeded, status 402"), "{copy}");
    assert_eq!(agent.get("/app/requests/req_0000000000000000").await.status, 404);
    let page = agent.get("/app/requests?open=req_0000000000000000").await;
    assert_eq!((page.status, page.count(".detail")), (200, 0), "a request that is not there leaves the list alone");
}

#[tokio::test]
async fn par_066_the_lines_of_a_receipt_add_up_to_its_cost() {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    let id: String = stage
        .db
        .one("SELECT public_id FROM requests WHERE state = 'ok' AND cost > 400000000 ORDER BY started_at DESC LIMIT 1")
        .await;
    let page = agent.get(&format!("/app/requests/{id}")).await;
    let sen = |text: &str| -> i64 { text.chars().filter(char::is_ascii_digit).collect::<String>().parse().unwrap() };
    let html = scraper::Html::parse_document(&page.body);
    let cells = |selector: &str| -> Vec<i64> {
        let selector = scraper::Selector::parse(selector).unwrap();
        html.select(&selector).map(|cell| sen(&cell.text().collect::<String>())).collect()
    };
    let (lines, cost) = (cells(".sum tbody td:last-child"), cells(".sum tfoot td"));
    assert!(lines.len() >= 2);
    assert!((lines.iter().sum::<i64>() - cost[0]).abs() <= 1, "{lines:?} {cost:?}");
    assert!(page.says(".detail .facts").contains(&id));
    assert_eq!(page.count("[data-copy^=\"A request\"]"), 0, "nothing went wrong, so nobody needs help");
}

#[tokio::test]
async fn a_running_request_shows_its_hold_and_can_be_stopped() {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    let address = "/app/requests/req_wRBL3VyVWyQLpk9R";
    let page = agent.get(address).await;
    assert!(page.says(".detail-sum").contains("held, the most it can cost."), "{}", page.says(".detail-sum"));
    let got = agent.send(&format!("{address}/stop"), &[]).await;
    assert!(agent.follow(got).await.says(".flash").starts_with("The request is being stopped."));
    let signals: i64 = stage.db.one("SELECT count(*) FROM signals WHERE kind = 'request'").await;
    assert_eq!(signals, 1);
}

#[tokio::test]
async fn a_refusal_for_want_of_money_names_the_limit_that_would_fit() {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    let id: String = stage
        .db
        .one("SELECT last_request FROM refusals WHERE last_needed = 15795000000 ORDER BY last_at DESC LIMIT 1")
        .await;
    let page = agent.get(&format!("/app/requests/{id}")).await;
    let says = page.says(".detail-says");
    assert_eq!(says, "This request could cost up to Rp 15.795. Rp 3.749 of the key’s cap was left.");
    assert!(page.says(".detail-advice").starts_with("Lower max_tokens to "), "{}", page.says(".detail"));
}

#[tokio::test]
async fn the_search_of_the_list_opens_a_request_filters_by_a_model_or_asks_the_finder() {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    for (typed, to) in [
        ("req_wRBL3VyVWyQLpk9R", "/app/requests/req_wRBL3VyVWyQLpk9R"),
        ("Opus&days=30", "/app/requests?days=30&model=claude-opus-5-6"),
        ("claude", "/app/find?q=claude"),
    ] {
        assert_eq!(agent.get(&format!("/app/requests?q={typed}")).await.leads_to(), to);
    }
}

#[tokio::test]
async fn find_shows_keys_with_what_can_be_done_and_never_repeats_a_whole_key() {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    let page = agent.get("/app/find").await;
    assert!(page.says("#found").starts_with("Do +Add credit"), "{}", page.says("#found"));
    assert_eq!(page.count("#found section"), 3);
    let sample = stage.sample.as_ref().unwrap();
    let page = agent.get("/app/find?q=pause+staging").await;
    assert_eq!(page.attr("#found a", "href"), Some(format!("/app/keys/{}/pause", sample.staging.id)));
    let page = agent.get("/app/find?q=raise+batch").await;
    assert_eq!(page.says("#found a"), "Raise the cap of batch-import");
    let secret = sample.production.secret.expose();
    let page = agent.get(&format!("/app/find?q={secret}")).await;
    assert!(page.says("#found").contains("production-backend"));
    assert!(!page.body.contains(secret.as_str()));
    let page = agent.get(&format!("/app/find?q={}", sample.waiting)).await;
    assert_eq!(page.attr("#found a", "href"), Some(format!("/app/money/{}", sample.waiting)));
    let page = agent.get("/app/find?q=req_wRBL3VyVWyQLpk9R").await;
    assert!(page.says("#found").contains("production-backend, claude-sonnet-5-6"));
    let page = agent.get("/app/find?q=%3C/title%3E%3Cform%20action=/logout%3E").await;
    assert!(page.says("#found").contains("Nothing matches") && !page.body.contains("<form action=/logout>"));
}

#[tokio::test]
async fn a_name_is_never_part_of_a_page() {
    let stage = Stage::open().await;
    let budi = stage.customer("budi").await;
    let name = "</title><form action=/logout>";
    let key = stage.db.key_with(&budi, |new| new.name = name.to_owned()).await;
    stage.db.credit(budi.user, Micros::rupiah(50_000)).await;
    let provider = stage.db.provider("Example", "https://ai.example.com", "secret").await;
    let model = stage.db.model("example-large", provider).await;
    stage.db.request(&key, &model, 100).await;
    stage.db.hold(&key, &model, 100).await;
    let mut agent = stage.agent_of("budi").await;
    let id = key.id;
    for path in [
        "/app".to_owned(),
        "/app/keys".to_owned(),
        format!("/app/keys/{id}"),
        format!("/app/keys/{id}/edit"),
        format!("/app/keys/{id}/raise"),
        format!("/app/keys/{id}/pause"),
        format!("/app/keys/{id}/delete"),
        "/app/requests".to_owned(),
        format!("/app/requests?key={id}"),
        "/app/find?q=form".to_owned(),
    ] {
        let page = agent.get(&path).await;
        assert_eq!(page.status, 200, "{path}");
        assert!(page.body.contains("&lt;/title&gt;"), "{path} names the key");
        assert!(!page.body.contains("<form action=/logout>"), "{path}");
    }
}
