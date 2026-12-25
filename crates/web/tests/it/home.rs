//! Home: what a new account sees, what a busy one sees, and what stands there when something cannot be read.

use std::time::Duration;

use blance_money::Micros;
use blance_store::switches::{self, NewSwitch, Target};
use blance_testkit::{Browser, Look};
use serde_json::json;

use crate::stage::{Plan, Stage};

#[tokio::test]
async fn par_034_a_new_account_has_three_steps_and_only_the_next_one_is_filled() {
    let stage = Stage::open().await;
    let budi = stage.customer("budi").await;
    let mut agent = stage.agent_of("budi").await;
    let page = agent.get("/app").await;
    assert_eq!((page.status, page.count(".steps li"), page.count(".steps .is-done")), (200, 3, 0));
    assert_eq!(page.says("h1 .hero-number"), "Rp 0");
    assert_eq!(page.says(".steps .button:not(.is-line)"), "Add credit");
    assert!(!page.words().contains("Your balance is empty"), "no banner beside the steps (PAR-007)");
    assert_eq!(page.count(".example-week"), 1);

    stage.db.credit(budi.user, Micros::rupiah(50_000)).await;
    let page = agent.get("/app").await;
    assert_eq!(page.count(".steps .is-done"), 1);
    assert_eq!(page.says(".steps .button:not(.is-line)"), "Create a key");
    let key = stage.db.key(&budi).await;
    let page = agent.get("/app").await;
    assert_eq!(
        (page.count(".steps .is-done"), page.says(".steps .button:not(.is-line)")),
        (2, "Connect your code".into())
    );

    let provider = stage.db.provider("Example", "https://ai.example.com", "secret").await;
    let model = stage.db.model("example-large", provider).await;
    stage.db.request(&key, &model, 100).await;
    let page = agent.get("/app").await;
    assert_eq!(page.count(".steps"), 0, "the first request ends the steps");
    assert!(page.says(".home-requests").contains("example-large"));
}

#[tokio::test]
async fn the_offers_of_a_new_account_count_answers_with_a_model_that_is_sold() {
    let stage = Stage::open().await;
    stage.customer("budi").await;
    let provider = stage.db.provider("Example", "https://ai.example.com", "secret").await;
    stage.db.model("example-large", provider).await;
    let page = stage.agent_of("budi").await.get("/app").await;
    let words = page.says(".new-floor");
    assert!(words.contains("Counted with example-large: 2.500 tokens in and 1.000 out cost"), "{words}");
    assert!(page.says(".pile-sign").contains("about"), "{words}");
}

#[tokio::test]
async fn par_008_without_online_payment_every_button_says_contact_us() {
    let stage = Plan { payments: false, ..Plan::default() }.open().await;
    stage.customer("budi").await;
    let page = stage.agent_of("budi").await.get("/app").await;
    assert_eq!(page.says(".steps .button:not(.is-line)"), "Contact us to buy credit");
    assert!(!page.words().contains("Add credit"), "{}", page.words());
}

/// PAR-011: everything comes with the first answer. PAR-035: the balance and the day it lasts to.
#[tokio::test]
async fn home_says_what_is_left_what_is_held_and_what_needs_somebody() {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    let page = agent.get("/app").await;
    assert_eq!(page.says("h1"), "Rp 202.268 left. At this week’s pace it lasts to Wednesday 30 December.");
    assert_eq!(page.says("#held"), "Rp 199.388 is free. Rp 2.880 is held by 3 running requests.");
    assert_eq!(page.says("#status"), "Working. 3 requests running, last answer 4 s ago.");
    let first = page.says(".problem");
    assert!(first.contains("batch-import has stopped"), "{first}");
    assert!(first.contains("14 requests have been refused since and cost nothing"), "{first}");
    assert!(first.contains("Raise the cap to"), "{first}");
    assert_eq!((page.count(".problem"), page.count("#running > li"), page.count("#finished > li")), (3, 3, 8));
    let live = page.attr("body", "data-live").unwrap();
    assert!(live.starts_with("/app/live?view=parts&from="), "{live}");
    assert_eq!(page.count("#table table"), 0, "the table comes only when somebody asks");
    assert!(agent.get("/app?table=1").await.count("#table tbody tr") > 10);
}

#[tokio::test]
async fn a_pause_of_the_service_says_why_and_that_nothing_is_charged() {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    let switch = NewSwitch {
        target: Target::All,
        reason: "larger servers".to_owned(),
        public_text: Some("We move to larger servers.".to_owned()),
        stop_running: false,
        until: None,
    };
    stage.db.write(move |tx| switches::set(tx, &switch, "ayu")).await;
    stage.db.later(Duration::from_secs(2));
    let status = agent.get("/app").await.says("#status");
    assert!(status.starts_with("Requests are paused since"), "{status}");
    assert!(status.contains("We move to larger servers. Nothing is charged."), "{status}");
}

#[tokio::test]
async fn low_credit_offers_amounts_with_the_day_they_last_to() {
    let stage = Stage::with_sample().await;
    stage.set("home.low_days", json!(30)).await;
    let page = stage.agent_of("rina").await.get("/app").await;
    let banner = page.says(".banner");
    assert!(banner.starts_with("About 7 days of credit left at this week’s pace."), "{banner}");
    assert!(page.says(".hero").contains("Rp 202.268"));
}

#[tokio::test]
async fn par_012_a_region_that_cannot_be_read_says_so_and_the_rest_stays() {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    // The statement of a page that only the list of requests needs.
    stage.db.sql("ALTER TABLE refusals RENAME TO refusals_away").await;
    let page = agent.get("/app/requests").await;
    assert_eq!(page.status, 500);
    assert!(page.says("main").contains("Your requests cannot be shown right now. Request ID"), "{}", page.says("main"));
    assert_eq!(page.attr("main .notice a", "href").as_deref(), Some("/app/requests"));
    assert_eq!(page.count(".places a"), 5, "the frame stays");
}

#[tokio::test]
async fn the_page_of_a_new_account_fits_every_size() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::open().await;
    stage.customer("budi").await;
    let provider = stage.db.provider("Example", "https://ai.example.com", "secret").await;
    stage.db.model("example-large", provider).await;
    let page = stage.page(&browser, Look::desktop(), Some("budi")).await;
    for (name, path) in [("new", "/app"), ("new-keys", "/app/keys"), ("new-requests", "/app/requests")] {
        stage.glance(&page, path, 200).await;
        page.goto(&format!("{}{path}", stage.url)).await;
        stage.picture(&page, name).await;
    }
}
