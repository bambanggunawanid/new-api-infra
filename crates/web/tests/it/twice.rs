//! Forms that are sent twice: a double click, a second tab, the button "Back", an answer that never came.

use std::time::Duration;

use blance_money::Micros;
use blance_testkit::{Buyer, TestKey};

use crate::stage::{Agent, Stage};

async fn shop() -> (Stage, Buyer, TestKey, Agent) {
    let stage = Stage::open().await;
    let budi = stage.customer("budi").await;
    stage.db.credit(budi.user, Micros::rupiah(50_000)).await;
    let key = stage.db.key(&budi).await;
    let agent = stage.agent_of("budi").await;
    (stage, budi, key, agent)
}

#[tokio::test]
async fn a_change_that_is_sent_twice_is_saved_both_times() {
    let (stage, _, key, mut agent) = shop().await;
    let address = format!("/app/keys/{}/edit", key.id);
    agent.get(&address).await;
    let form = agent.form(&address, &[("name", "renamed"), ("expires", "2027-01-31")]);
    let (mut one, mut second) = (agent.clone(), agent.clone());
    let (one, two) = tokio::join!(one.post(&address, &form), second.post(&address, &form));
    assert_eq!((one.status, two.status), (303, 303), "{}", two.says(".notice"));
    assert_eq!(second.follow(two).await.says(".flash"), "The changes are saved.");
    assert_eq!(stage.db.one::<String>("SELECT name || version FROM api_keys").await, "renamed2");
    // The same version with another wish is another matter.
    let late = agent.post(&address, &form.replace("renamed", "other")).await;
    assert_eq!(late.status, 422);
    assert!(late.says(".notice").starts_with("This key was changed somewhere else"), "{}", late.says(".notice"));
}

#[tokio::test]
async fn a_key_that_is_deleted_twice_is_deleted_and_not_missing() {
    let (stage, _, key, mut agent) = shop().await;
    let address = format!("/app/keys/{}/delete", key.id);
    agent.get(&address).await;
    let form = agent.form(&address, &[]);
    for _ in 0..2 {
        let got = agent.post(&address, &form).await;
        let page = agent.follow(got).await;
        assert_eq!((page.path.as_str(), page.status), ("/app/keys", 200));
        assert_eq!(page.says(".flash"), "my-app is deleted. What it spent stays in your statement.");
    }
    assert_eq!(agent.get(&address).await.leads_to(), "/app/keys");
    // Nobody else learns that there was such a key.
    stage.customer("dewi").await;
    let mut other = stage.agent_of("dewi").await;
    assert_eq!(other.get(&address).await.status, 404);
}

#[tokio::test]
async fn a_form_for_a_new_key_makes_one_key_and_says_so_when_it_comes_back() {
    let (stage, _, _, mut agent) = shop().await;
    agent.get("/app/keys/new").await;
    let form = agent.form("/app/keys/new", &[("name", "first")]);
    let (mut one, mut two) = (agent.clone(), agent.clone());
    let (one, two) = tokio::join!(one.post("/app/keys/new", &form), two.post("/app/keys/new", &form));
    let made = one.leads_to().to_owned();
    assert_eq!(two.leads_to(), made);

    // A slow answer was stopped, the name corrected, and the page sent again.
    let page = agent.post("/app/keys/new", &form.replace("name=first", "name=second")).await;
    assert_eq!((page.status, page.attr("#name", "value").as_deref()), (422, Some("second")));
    assert!(page.says(".notice").starts_with("This form has made a key already."), "{}", page.says(".notice"));
    let got = agent.send("/app/keys/new", &[]).await;
    assert_eq!(agent.follow(got).await.says("h1"), "second", "the page that came back makes another one");

    agent.get(&format!("{made}/delete")).await;
    agent.send(&format!("{made}/delete"), &[]).await;
    let got = agent.post("/app/keys/new", &form).await;
    assert_eq!(got.leads_to(), "/app/keys");
    assert!(agent.follow(got).await.says(".flash").starts_with("That key was made and deleted already."));
    assert_eq!(stage.db.one::<i64>("SELECT count(*) FROM api_keys WHERE state <> 'deleted'").await, 2);
}

#[tokio::test]
async fn raising_twice_raises_once() {
    let (stage, _, key, mut agent) = shop().await;
    let address = format!("/app/keys/{}/raise", key.id);
    agent.get(&address).await;
    let form = agent.form(&address, &[("cap", "own"), ("own", "900.000")]);
    let (mut one, mut two) = (agent.clone(), agent.clone());
    let (one, two) = tokio::join!(one.post(&address, &form), two.post(&address, &form));
    assert_eq!((one.status, two.status, agent.post(&address, &form).await.status), (303, 303, 303));
    assert_eq!(stage.db.one::<i64>("SELECT cap / 1000000 FROM api_keys").await, 900_000);
}

#[tokio::test]
async fn a_key_that_we_stopped_is_neither_paused_nor_promised_back() {
    let (stage, _, key, mut agent) = shop().await;
    let page = format!("/app/keys/{}", key.id);
    agent.get(&page).await;
    let form = agent.form("/logout", &[]);
    stage.db.sql("UPDATE api_keys SET state = 'blocked', state_by = 'operator', state_at = 1").await;
    let says = "This key was stopped by our team. Contact support.";
    let got = agent.get(&format!("{page}/pause")).await;
    assert_eq!((got.leads_to(), agent.follow(got.clone()).await.says(".flash").as_str()), (page.as_str(), says));
    let got = agent.post(&format!("{page}/pause"), &form).await;
    assert_eq!(agent.follow(got).await.says(".flash"), says);
    assert_eq!(stage.db.one::<String>("SELECT state FROM api_keys").await, "blocked");
}

#[tokio::test]
async fn security_6_only_the_session_that_made_a_key_sees_it_without_a_question() {
    let (stage, _, _, _) = shop().await;
    let mut second = stage.agent_of("budi").await;
    stage.db.later(Duration::from_secs(20 * 60));
    let mut first = stage.agent_of("budi").await;
    first.get("/app/keys/new").await;
    let made = first.send("/app/keys/new", &[("name", "fresh")]).await.leads_to().to_owned();
    assert!(first.get(&made).await.says("#secret-text").starts_with("sk-blc-"));
    let page = second.get(&made).await;
    assert_eq!((page.count("#secret-text"), page.says(".key-hidden button")), (0, "Reveal".to_owned()));
    let asks = second.send(&format!("{made}/reveal"), &[]).await;
    assert_eq!((asks.status, asks.count("#_proof")), (422, 1));
}

#[tokio::test]
async fn two_keys_with_one_name_are_told_apart_by_their_last_characters() {
    let (stage, budi, _, mut agent) = shop().await;
    let twin = stage.db.key(&budi).await;
    let end = twin.secret.expose()[twin.secret.expose().len() - 4..].to_owned();
    let page = agent.get("/app/find?q=raise+my-app").await;
    assert!(page.says("#found").contains(&format!("Raise the cap of my-app …{end}")), "{}", page.says("#found"));
    let provider = stage.db.provider("Example", "https://ai.example.com", "secret").await;
    let model = stage.db.model("example-large", provider).await;
    stage.db.request(&twin, &model, 10).await;
    let page = agent.get("/app/requests").await;
    assert!(page.says("#key").contains(&format!("my-app …{end}")), "{}", page.says("#key"));
}
