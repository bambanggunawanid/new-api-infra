//! Keys: the list, a new one, every change, and what each page says when something is wrong.

use std::time::Duration;

use blance_money::Micros;
use blance_testkit::{Browser, Look};

use crate::stage::{Agent, Got, PASSWORD, Stage, press};

/// Makes a key through its page and gives back the page of the key.
async fn make(agent: &mut Agent, fields: &[(&str, &str)]) -> Got {
    agent.get("/app/keys/new").await;
    let got = agent.send("/app/keys/new", fields).await;
    assert_eq!(got.status, 303, "{}", got.words());
    agent.follow(got).await
}

fn id(page: &Got) -> String {
    page.path.split(['/', '?']).nth(3).unwrap().to_owned()
}

#[tokio::test]
async fn the_list_begins_with_what_needs_somebody_and_repairs_it_in_place() {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    let page = agent.get("/app/keys").await;
    assert_eq!(page.says("h1"), "6 keys. 1 stopped, 1 near its cap.");
    assert_eq!(page.says(".key-row.is-open h2"), "batch-import");
    assert!(page.says(".key-story").contains("requests in 2 days"), "{}", page.says(".key-story"));
    assert!(page.says(".keys-sum").starts_with("Together the keys may still spend Rp 292.455"));
    assert_eq!(page.count(".keys-filter"), 0, "six keys need no search");
    let closed = agent.get("/app/keys?key=").await;
    assert_eq!(closed.count(".is-open"), 0);

    let batch = stage.sample.as_ref().unwrap().batch.id;
    agent.get("/app/keys").await;
    let got = agent.send(&format!("/app/keys/{batch}/raise"), &[]).await;
    let page = agent.follow(got).await;
    assert_eq!(page.says(".flash"), "The cap of batch-import is Rp 98.900 now. It answers again.");
    // The same form once more changes nothing.
    agent.page = closed.body.clone();
    let got = agent.get(&format!("/app/keys/{batch}/raise")).await;
    assert_eq!(got.status, 200);
    let got = agent.send(&format!("/app/keys/{batch}/raise"), &[("cap", "98900")]).await;
    assert_eq!(agent.follow(got).await.says(".flash"), "The cap of batch-import is Rp 98.900 now.");
}

/// PAR-061: a link can fill in the name, the cap and the period.
#[tokio::test]
async fn par_051_a_new_key_is_shown_whole_for_ten_minutes_and_a_reload_makes_no_second_one() {
    let stage = Stage::open().await;
    stage.customer("budi").await;
    let mut agent = stage.agent_of("budi").await;
    assert_eq!(agent.get("/app/keys").await.says("h1"), "No keys yet.");
    let page = agent.get("/app/keys/new?name=my-app&cap=73.000&period=month").await;
    assert_eq!(page.attr("#name", "value").as_deref(), Some("my-app"));
    assert_eq!(page.attr("#own", "value").as_deref(), Some("73.000"));
    let form = agent.form("/app/keys/new", &[]);
    let got = agent.post("/app/keys/new", &form).await;
    let page = agent.follow(got).await;
    assert_eq!(page.says("h1"), "my-app");
    assert_eq!(page.says(".flash"), "my-app is ready. It may spend Rp 73.000 a month.");
    let secret = page.says("#secret-text");
    assert!(secret.starts_with("sk-blc-") && secret.len() > 40);
    let lines = page.says("#secret-env");
    for line in ["OPENAI_BASE_URL=https://api.example.com/v1", "ANTHROPIC_BASE_URL=https://api.example.com"] {
        assert!(lines.contains(line), "{lines}");
    }
    assert!(lines.contains(&format!("ANTHROPIC_API_KEY={secret}")));
    let again = agent.post("/app/keys/new", &form).await;
    assert_eq!(again.leads_to(), format!("/app/keys/{}", id(&page)));
    assert_eq!(agent.get("/app/keys").await.says("h1"), "1 key. It waits for credit.");
    stage.db.later(Duration::from_secs(11 * 60));
    let later = agent.get(&format!("/app/keys/{}", id(&page))).await;
    assert!(!later.body.contains(&secret), "after ten minutes it is hidden again");
}

#[tokio::test]
async fn par_054_a_wrong_form_comes_back_filled_with_a_sentence_at_every_field() {
    let stage = Stage::open().await;
    stage.customer("budi").await;
    let mut agent = stage.agent_of("budi").await;
    agent.get("/app/keys/new").await;
    let fields = [
        ("name", " "),
        ("cap", "own"),
        ("own", "50k"),
        ("models_are", "some"),
        ("addresses", "203.0.113.7\n203.0.113.999"),
        ("expires", "2020-01-01"),
    ];
    let page = agent.send("/app/keys/new", &fields).await;
    assert_eq!(page.status, 422);
    assert_eq!(page.says("#name-error"), "Give the key a name.");
    assert_eq!(page.says("#own-error"), "That is not an amount in rupiah. Write it like 50.000.");
    assert_eq!(page.says("#models-error"), "Pick at least one model, or allow all models.");
    assert!(page.says("#addresses-error").starts_with("203.0.113.999 is not an address."));
    assert_eq!(page.says("#expires-error"), "Choose a date in the future, or leave it empty.");
    assert_eq!(page.attr("#own", "value").as_deref(), Some("50k"));
    assert_eq!(page.count("details.more[open]"), 1, "the part with the mistake is open");
    assert_eq!(agent.get("/app/keys").await.says("h1"), "No keys yet.");
}

#[tokio::test]
async fn par_056_a_change_keeps_what_nobody_touched_and_never_overwrites_somebody_else() {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    let staging = stage.sample.as_ref().unwrap().staging.id;
    let address = format!("/app/keys/{staging}/edit");
    let page = agent.get(&address).await;
    assert_eq!(page.attr("#cap", "value").as_deref(), Some("32.600"));
    let got = agent.send(&address, &[]).await;
    assert_eq!(agent.follow(got).await.says(".flash"), "Nothing was changed.");

    agent.get(&address).await;
    let page = agent.send(&address, &[("cap", "20.000")]).await;
    assert_eq!(page.status, 422);
    assert!(
        page.says("#cap-error").starts_with("This key has already spent Rp 28.451 and holds Rp 400"),
        "{}",
        page.says("#cap-error")
    );

    agent.get(&address).await;
    let old = agent.page.clone();
    let fields = [
        ("name", "staging two"),
        ("models_are", "some"),
        ("models", "gpt-5-mini"),
        ("addresses", "2001:db8::/32, 203.0.113.7"),
        ("expires", "2026-12-31"),
    ];
    let got = agent.send(&address, &fields).await;
    let page = agent.follow(got).await;
    let rules = page.says(".key-side .facts");
    assert_eq!(page.says("h1"), "staging two");
    for part in ["Rp 32.600 in all", "gpt-5-mini", "2001:db8::/32", "203.0.113.7/32", "31 Dec 2026"] {
        assert!(rules.contains(part), "{part}: {rules}");
    }
    let page = agent.get(&address).await;
    assert_eq!(page.attr("#expires", "value").as_deref(), Some("2026-12-31"));
    assert!(page.says("#addresses").contains("203.0.113.7") && !page.says("#addresses").contains("/32 "));

    agent.page = old;
    let page = agent.send(&address, &[("name", "mine")]).await;
    assert_eq!(page.status, 422);
    assert!(page.says(".notice").starts_with("This key was changed somewhere else"), "{}", page.says(".notice"));
    assert_eq!(page.attr("#name", "value").as_deref(), Some("staging two"), "it shows the key as it is");
}

#[tokio::test]
async fn par_057_a_cap_below_what_was_spent_is_no_raise() {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    let batch = stage.sample.as_ref().unwrap().batch.id;
    let address = format!("/app/keys/{batch}/raise");
    let page = agent.get(&address).await;
    assert_eq!(page.says("h1"), "Raise the cap. batch-import has spent its Rp 48.900.");
    let page = agent.send(&address, &[("cap", "own"), ("own", "40.000")]).await;
    assert_eq!(page.status, 422);
    assert_eq!(page.says("#own-error"), "This key has already spent Rp 48.900. Enter a higher cap, or pause the key.");
    assert_eq!(page.attr("#own", "value").as_deref(), Some("40.000"));
    let got = agent.send(&address, &[("cap", "own"), ("own", "Rp 1.000.000,00")]).await;
    assert_eq!(got.leads_to(), format!("/app/keys/{batch}"));
    assert!(agent.follow(got).await.says(".key-side .facts").contains("Rp 1.000.000 in all"));
}

#[tokio::test]
async fn par_058_pausing_and_resuming_count_at_once_and_go_back_to_where_the_switch_stood() {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    let production = stage.sample.as_ref().unwrap().production.id;
    let address = format!("/app/keys/{production}");
    agent.get("/app/keys?key=").await;
    agent.headers.push(("referer", format!("{}/app/keys?key=", stage.url)));
    let got = agent.send(&format!("{address}/pause"), &[]).await;
    assert_eq!(got.leads_to(), "/app/keys?key=");
    let page = agent.follow(got).await;
    assert_eq!(page.says(".flash"), "production-backend is paused. 2 requests run still.");
    assert_eq!(page.attr(".key-row.is-new", "id"), Some(production.to_string()), "its row is marked (PAR-013)");
    let page = agent.get(&address).await;
    assert!(page.says(".key-lead").starts_with("Paused by you."), "{}", page.says(".key-lead"));
    assert!(page.says(".key-running").starts_with("2 requests that began before still run"));
    let got = agent.send(&format!("{address}/stop"), &[]).await;
    assert!(agent.follow(got).await.says(".flash").starts_with("The running requests are being stopped."));
    let got = agent.send(&format!("{address}/resume"), &[]).await;
    let page = agent.follow(got).await;
    assert_eq!(page.says(".flash"), "production-backend is allowed. It answers again.");
    let asks = agent.get(&format!("{address}/pause")).await;
    assert_eq!(asks.says("h1"), "Pause production-backend?");
    let got = agent.send(&format!("{address}/pause"), &[("stop", "yes")]).await;
    assert!(agent.follow(got).await.says(".flash").ends_with("Its running requests are stopped."));
}

#[tokio::test]
async fn security_6_what_lets_more_be_spent_asks_who_it_is_after_twelve_hours_and_a_whole_key_after_fifteen_minutes() {
    let stage = Stage::open().await;
    let budi = stage.customer("budi").await;
    stage.db.credit(budi.user, Micros::rupiah(50_000)).await;
    let key = stage.db.key(&budi).await;
    let mut agent = stage.agent_of("budi").await;
    let address = format!("/app/keys/{}", key.id);
    // For ten minutes a new key is shown without asking.
    stage.db.later(Duration::from_secs(11 * 60));
    agent.get(&address).await;
    let page = agent.send(&format!("{address}/reveal"), &[]).await;
    assert_eq!(page.status, 200);
    assert_eq!(page.says("#secret-text"), *key.secret.expose());
    assert_eq!(page.attr("body", "data-live"), None, "asking for this page again would send the form again");
    assert_eq!(agent.get(&format!("{address}/reveal")).await.leads_to(), address);

    stage.db.later(Duration::from_secs(16 * 60));
    agent.get(&address).await;
    let page = agent.send(&format!("{address}/reveal"), &[]).await;
    assert_eq!((page.status, page.count("#_proof")), (422, 1));
    let page = agent.send(&format!("{address}/reveal"), &[("_proof", "wrong")]).await;
    assert_eq!(page.status, 422);
    assert!(!page.says("#_proof-error").is_empty() && !page.body.contains(key.secret.expose().as_str()));
    let page = agent.send(&format!("{address}/reveal"), &[("_proof", PASSWORD)]).await;
    assert_eq!((page.status, page.says("#secret-text")), (200, key.secret.expose().clone()));

    stage.db.later(Duration::from_secs(13 * 3_600));
    agent.get(&address).await;
    // A pause never asks.
    let got = agent.send(&format!("{address}/pause"), &[]).await;
    agent.follow(got).await;
    let page = agent.send(&format!("{address}/resume"), &[]).await;
    assert_eq!((page.status, page.count("#_proof")), (422, 1));
    let page = agent.get("/app/keys/new").await;
    assert_eq!(page.count("#_proof"), 1, "the form asks before anything is typed");
    let page = agent.send("/app/keys/new", &[("name", "shop")]).await;
    assert_eq!((page.status, page.attr("#name", "value").as_deref()), (422, Some("shop")));
    let got = agent.send("/app/keys/new", &[("_proof", PASSWORD)]).await;
    assert_eq!(agent.follow(got).await.says("h1"), "shop");
}

#[tokio::test]
async fn par_059_a_deleted_key_is_gone_and_its_requests_stay() {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    let batch = stage.sample.as_ref().unwrap().batch.id;
    let page = agent.get(&format!("/app/keys/{batch}/delete")).await;
    assert_eq!(page.says("h1"), "Delete batch-import?");
    let got = agent.send(&format!("/app/keys/{batch}/delete"), &[]).await;
    let page = agent.follow(got).await;
    assert_eq!(page.says(".flash"), "batch-import is deleted. What it spent stays in your statement.");
    assert_eq!(page.says("h1"), "5 keys. 1 near its cap.");
    assert_eq!(agent.get(&format!("/app/keys/{batch}")).await.leads_to(), "/app/keys");
    let home = agent.get("/app").await;
    assert_eq!(home.status, 200);
    assert!(home.says(".legend-keys").contains("Rp 48.900deleted"), "{}", home.says(".legend-keys"));
    let page = agent.get(&format!("/app/requests?key={batch}")).await;
    assert!(page.says(".chips").contains("batch-import"), "{}", page.says(".chips"));
    assert!(page.count("#finished li, .requests-list li") > 5);
}

#[tokio::test]
async fn somebody_elses_key_is_not_there() {
    let stage = Stage::with_sample().await;
    stage.customer("budi").await;
    let mut agent = stage.agent_of("budi").await;
    let batch = stage.sample.as_ref().unwrap().batch.id;
    for page in ["", "/edit", "/raise", "/pause", "/delete"] {
        assert_eq!(agent.get(&format!("/app/keys/{batch}{page}")).await.status, 404, "{page}");
    }
    let token = agent.get("/app/keys/new").await.attr("[name=_csrf]", "value").unwrap();
    for act in ["pause", "resume", "reveal", "delete", "stop", "raise", "edit"] {
        let body = format!("_csrf={token}&cap=100000&name=a");
        let got = agent.post(&format!("/app/keys/{batch}/{act}"), &body).await;
        assert_eq!(got.status, 404, "{act}");
    }
    assert_eq!(agent.get("/app/keys/not-an-id").await.status, 404);
}

#[tokio::test]
async fn from_twelve_keys_on_there_are_filters_a_search_and_pages_of_fifty() {
    let stage = Stage::open().await;
    let budi = stage.customer("budi").await;
    for n in 0..60 {
        stage.db.key_with(&budi, |new| new.name = format!("worker-{n:02}")).await;
    }
    let mut agent = stage.agent_of("budi").await;
    make(&mut agent, &[("name", "layananpelanggantokodaringnusantaraserverutama2026")]).await;
    let page = agent.get("/app/keys").await;
    assert_eq!((page.says("h1").as_str(), page.count(".key-row")), ("61 keys. They wait for credit.", 51));
    assert_eq!(page.says(".pages p"), "1 to 50 of 61");
    let next = page.attr(".pages a[rel=next]", "href").unwrap();
    let page = agent.get(&next).await;
    assert_eq!((page.says(".pages p").as_str(), page.count(".key-row")), ("51 to 61 of 61", 12));
    let page = agent.get("/app/keys?q=WORKER-1").await;
    assert_eq!(page.count(".key-row"), 11);
    let page = agent.get("/app/keys?q=nobody").await;
    assert!(page.says(".keys-none").starts_with("No key matches “nobody”."));
    let page = agent.get("/app/keys?state=paused").await;
    assert!(page.says(".keys-none").starts_with("No key is in this state now."));
    let Some(browser) = Browser::start().await else { return };
    let page = stage.page(&browser, Look::desktop(), Some("budi")).await;
    stage.glance(&page, "/app/keys", 200).await;
}

#[tokio::test]
async fn e02_a_key_lives_its_whole_life_without_scripts() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::open().await;
    stage.customer("budi").await;
    let page = stage.page(&browser, Look::desktop().without_script(), Some("budi")).await;
    page.goto(&format!("{}/app/keys/new", stage.url)).await;
    page.fill("#name", "phone-app").await;
    press(&page, ".new-key .actions button").await;
    page.wait_for("#secret-text").await;
    assert_eq!(page.text("h1").await, "phone-app");
    press(&page, ".switch").await;
    page.wait_for_text(".flash", "phone-app is paused.").await;
    press(&page, ".switch").await;
    page.wait_for_text(".flash", "phone-app is allowed.").await;
    press(&page, ".key-words .actions a[href$=raise]").await;
    page.wait_for(".raise-page").await;
    press(&page, ".raise-page button.is-wide").await;
    page.wait_for_text(".flash", "The cap of phone-app is").await;
    press(&page, ".key-delete a").await;
    page.wait_for(".question").await;
    press(&page, ".question .is-danger").await;
    page.wait_for_text(".flash", "phone-app is deleted.").await;
    page.assert_clean().await;
}

#[tokio::test]
async fn a_cap_that_somebody_else_changed_is_shown_before_it_is_raised() {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    let batch = stage.sample.as_ref().unwrap().batch.id;
    let address = format!("/app/keys/{batch}/raise");
    agent.get(&address).await;
    let mut other = agent.clone();
    let got = other.send(&address, &[("cap", "148900")]).await;
    assert_eq!(got.status, 303);
    let page = agent.send(&address, &[("cap", "98900")]).await;
    assert_eq!(page.status, 422);
    assert!(page.says(".notice").starts_with("This key was changed somewhere else"), "{}", page.says(".notice"));
    assert!(page.says("h1").contains("of Rp 148.900 left."), "{}", page.says("h1"));
    // The same wish as the other one had is done already.
    agent.get(&address).await;
    let got = agent.send(&address, &[("cap", "own"), ("own", "148.900")]).await;
    assert_eq!(agent.follow(got).await.says(".flash"), "The cap of batch-import is Rp 148.900 now.");
}

#[tokio::test]
async fn a_key_stopped_by_us_leads_to_support_and_cannot_be_resumed() {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    let key = stage.sample.as_ref().unwrap().staging.clone();
    let blocked = "UPDATE api_keys SET state = 'blocked', state_by = 'operator', state_at = 1, version = version + 1";
    stage.db.sql(format!("{blocked} WHERE id = {}", key.row.0)).await;
    let page = agent.get(&format!("/app/keys/{}", key.id)).await;
    assert!(page.says(".key-lead").starts_with("Stopped by us."), "{}", page.says(".key-lead"));
    assert_eq!(page.attr(".key-words .actions a", "href").as_deref(), Some("mailto:help@example.com"));
    assert_eq!(page.count(".switch"), 0);
    let home = agent.get("/app").await;
    assert!(home.says(".problem").contains("staging was stopped by us"), "{}", home.says(".problem"));
    let form = agent.form("/logout", &[]);
    let got = agent.post(&format!("/app/keys/{}/resume", key.id), &form).await;
    assert!(agent.follow(got).await.says(".flash").contains("Contact support"));
}

/// PAR-151, on the customers' side: whoever pastes a whole key finds it, and no page and no address keeps it.
#[tokio::test]
async fn par_151_a_whole_key_in_a_search_is_found_and_not_repeated() {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    let key = &stage.sample.as_ref().unwrap().staging;
    let secret = key.secret.expose();
    let got = agent.get(&format!("/app/keys?q={secret}&state=")).await;
    assert_eq!(got.leads_to(), format!("/app/keys?q={}", &secret[..11]));
    let page = agent.follow(got).await;
    assert_eq!(page.count(".key-row:not(.is-credit)"), 1);
    assert_eq!(page.count(&format!("[id='{}']", key.id)), 1, "the row of this key");
    let got = agent.get(&format!("/app/requests?q={secret}")).await;
    assert_eq!(got.leads_to(), format!("/app/keys?q={}", &secret[..11]), "not to a page that has it in its address");
    for path in ["/app/build/prices", "/app/find", "/app/requests"] {
        let page = agent.open(&format!("{path}?q={secret}")).await;
        assert_eq!(page.status, 200, "{path}");
        assert!(!page.body.contains(secret.as_str()), "{path} repeats it");
    }
}
