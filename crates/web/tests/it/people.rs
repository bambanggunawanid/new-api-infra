//! What Home, the list of keys and the page of a key say to people whose credit or whose caps are nearly used up.

use blance_testkit::{Browser, Look};

use crate::stage::Stage;

#[tokio::test]
async fn a_few_rupiah_do_not_count_as_working_when_the_last_request_did_not_fit() {
    let stage = Stage::with_sample().await;
    stage.zero().await;
    let mut agent = stage.agent_of("zero").await;
    let page = agent.get("/app").await;
    let status = page.says("#status");
    let short = "Requests are refused. Rp 3 is too little for your last request, which could cost Rp 1.076.";
    assert_eq!(status, short);
    assert_eq!(page.says("h1"), "Rp 3 left, too little to go on.", "no forecast for what cannot be spent");
    assert_eq!(page.count(".banner"), 0, "the amounts to add stand beside the balance already");
    assert!(page.says(".hero").contains("Add Rp"), "{}", page.says(".hero"));
    assert!(page.says(".legend-keys").contains("waits for credit"), "{}", page.says(".legend-keys"));

    let page = agent.get("/app/keys").await;
    assert_eq!(page.says("h1"), "1 key. It waits for credit.");
    let banner = page.says(".banner");
    assert!(banner.starts_with("Your credit is too low. Requests are refused until you add credit."), "{banner}");
    let row = page.says(".key-row:not(.is-credit)");
    assert!(row.contains("Waits for credit") && row.contains("Add credit"), "{row}");
    assert!(!row.contains("Working") && !row.contains("reaches its cap"), "{row}");
    let page = agent.get(&page.attr(".key-row:not(.is-credit) h2 a", "href").unwrap()).await;
    assert!(page.says(".key-lead").starts_with("Waits for credit. There is too little"), "{}", page.says(".key-lead"));
    assert_eq!(page.says(".key-words .button:not(.is-line)"), "Add credit");
    // Columns, days and rows round alike.
    assert_eq!(page.says(".days li:nth-child(6) b"), "4.998");
}

/// PAR-293
#[tokio::test]
async fn a_cap_that_starts_again_tonight_says_so_everywhere() {
    let stage = Stage::with_sample().await;
    stage.low().await;
    let mut agent = stage.agent_of("low").await;
    let left = "Rp 5 left of Rp 2.000 today. It starts again at 00:00 WIB.";
    let home = agent.get("/app").await;
    assert!(home.says(".home-needs").contains(left), "{}", home.says(".home-needs"));
    let page = agent.get("/app/keys?key=").await;
    assert!(page.says(".keys").contains(left), "{}", page.says(".keys"));
    let page = agent.get(&page.attr(".key-row h2 a[href^='/app/keys/']", "href").unwrap()).await;
    assert!(page.says(".key-lead").starts_with("Stopped by us. Its requests have been refused since yesterday 09:00"));
    let daily: String = stage.db.one("SELECT public_id FROM api_keys WHERE name = 'daily-bot'").await;
    let page = agent.get(&format!("/app/keys/{daily}")).await;
    assert_eq!(page.says(".runner-left"), "Rp 5 left of its daily cap of Rp 2.000");
    assert_eq!(page.says(".key-lead"), "Near its cap. It starts again at 00:00 WIB.");
    // An amount that fits the cap, not thirteen times as much.
    assert_eq!(page.attr(".raise [checked]", "value").as_deref(), Some("4000"));
}

#[tokio::test]
async fn an_expired_key_is_counted_and_has_no_switch() {
    let stage = Stage::with_sample().await;
    stage.low().await;
    let mut agent = stage.agent_of("low").await;
    let page = agent.get("/app/keys?key=").await;
    assert_eq!(page.says("h1"), "4 keys. 1 stopped, 1 expired, 1 near its cap.");
    let old: String = stage.db.one("SELECT public_id FROM api_keys WHERE name = 'old-bot'").await;
    let row = format!("[id='{old}']");
    assert_eq!(
        (page.count(&format!("{row} .switch")), page.says(&format!("{row} .key-acts"))),
        (0, "Set a new date".into())
    );
    let page = agent.get(&format!("/app/keys/{old}")).await;
    assert_eq!(page.count(".switch"), 0);
    let warung: String = stage.db.one("SELECT public_id FROM api_keys WHERE name = 'warung-bot'").await;
    let lead = agent.get(&format!("/app/keys/{warung}")).await.says(".key-lead");
    assert!(lead.contains("It ends on 24 Dec 2026, before it reaches its cap"), "{lead}");
}

#[tokio::test]
async fn a_key_stopped_by_us_is_named_above_the_floor_of_a_phone() {
    let stage = Stage::with_sample().await;
    stage.low().await;
    let page = stage.agent_of("low").await.get("/app").await;
    assert_eq!(page.says(".hero-alert"), "leaked-bot was stopped by us. Contact support");
    assert_eq!(page.attr(".hero-alert a", "href").as_deref(), Some("mailto:help@example.com"));
    let page = stage.agent_of("rina").await.get("/app").await;
    assert_eq!(page.says(".hero-alert"), "batch-import has stopped. Raise its cap");
    // Yesterday's answers carry their day.
    let page = stage.agent_of("low").await.get("/app").await;
    let days: Vec<String> = (1..=8).map(|n| page.says(&format!("#finished li:nth-child({n}) time"))).collect();
    assert_eq!(days[..3], ["12:00:00", "11:00:00", "11:00:00yesterday"], "{days:?}");
}

/// PAR-041: Home names the five keys that need somebody first and leads to the others.
#[tokio::test]
async fn home_and_the_list_of_keys_count_the_same_keys() {
    let stage = Stage::with_sample().await;
    stage.many().await;
    let mut agent = stage.agent_of("many").await;
    let home = agent.get("/app").await;
    let keys = agent.get("/app/keys").await;
    assert_eq!(keys.says("h1"), "61 keys. 9 near their cap.");
    assert_eq!((home.says("#needs"), home.count(".problem")), ("Needs you 9".into(), 5));
    assert_eq!(home.says(".problems-more"), "4 more keys are near their cap");
    let more = home.attr(".problems-more a", "href").unwrap();
    assert_eq!(agent.get(&more).await.count(".key-row:not(.is-credit)"), 9);
}

#[tokio::test]
async fn par_050_the_note_about_caps_stands_only_where_the_credit_ends_first() {
    let stage = Stage::open().await;
    let budi = stage.customer("budi").await;
    stage.db.credit(budi.user, blance_money::Micros::rupiah(50_000)).await;
    stage.db.key_with(&budi, |new| new.cap = blance_money::Micros::rupiah(50_000)).await;
    let mut agent = stage.agent_of("budi").await;
    assert_eq!(agent.get("/app/keys").await.count(".keys-sum"), 0);
    stage.db.key(&budi).await;
    assert_eq!(agent.get("/app/keys").await.count(".keys-sum"), 1);
}

/// Home, keys and requests of one of them in every size.
async fn walk(name: &str, make: impl AsyncFn(&Stage)) {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::with_sample().await;
    make(&stage).await;
    let page = stage.page(&browser, Look::desktop(), Some(name)).await;
    for (place, path) in [("home", "/app"), ("keys", "/app/keys?key="), ("requests", "/app/requests")] {
        stage.glance(&page, path, 200).await;
        page.goto(&format!("{}{path}", stage.url)).await;
        stage.picture(&page, &format!("{name}-{place}")).await;
    }
}

#[tokio::test]
async fn pages_without_credit_fit_every_size() {
    walk("zero", async |stage| drop(stage.zero().await)).await;
}

#[tokio::test]
async fn pages_with_keys_in_every_state_fit_every_size() {
    walk("low", async |stage| drop(stage.low().await)).await;
}

#[tokio::test]
async fn pages_with_the_largest_amounts_and_the_longest_names_fit_every_size() {
    walk("rich", async |stage| drop(stage.rich().await)).await;
}

#[tokio::test]
async fn pages_with_sixty_one_keys_fit_every_size() {
    walk("many", async |stage| drop(stage.many().await)).await;
}
