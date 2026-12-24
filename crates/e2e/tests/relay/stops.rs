//! Who is served at all, and the switches of the operators while answers run on two servers (E19).

use std::time::{Duration, Instant};

use blance_e2e::{PATIENCE, Slot, Told, messages, read_until, streamed};
use blance_testkit::{Answer, End, Gate, eventually};

use crate::{COUNT, MESSAGES, Shop};

#[tokio::test]
async fn e19_without_the_maker_s_word_only_our_own_accounts_are_served() {
    let shop = Shop::with(async |stack, _| {
        stack.db.sql("UPDATE providers SET approval_ref = NULL, approval_at = NULL, approval_by = NULL").await;
    })
    .await;
    let own = shop.db.customer_with("us", |new| (new.credit, new.internal) = (crate::RP(100_000), true)).await;
    let own = shop.caller(&shop.db.key(&own).await);
    assert_eq!(shop.ask(MESSAGES, &messages("halo")).await.refusal(), (503, "model_unavailable".to_owned()));
    assert_eq!(shop.ask(COUNT, &messages("halo")).await.status, 503);
    assert_eq!(shop.caller.get("/v1/models").await.json()["data"], serde_json::json!([]));
    assert_eq!(shop.maker().paid_calls(), 0);
    assert_eq!(own.ask(MESSAGES, &messages("halo")).await.status, 200);
    shop.is_clean().await;
}

#[tokio::test]
async fn e19_a_country_that_is_unknown_missing_or_not_on_the_list_is_refused() {
    let shop = Shop::with(async |stack, _| {
        stack.db.sql(r#"UPDATE providers SET countries = '["ID","SG"]'"#).await;
    })
    .await;
    // What the edge says is what counts, so this asks the server itself.
    let caller = shop.caller_at(Slot::Blue, &shop.caller.key);
    for good in ["ID", "SG"] {
        assert_eq!(caller.in_country(Some(good)).ask(MESSAGES, &messages("halo")).await.status, 200, "{good}");
    }
    let calls = shop.maker().seen().len();
    for bad in [Some("XX"), Some("T1"), Some(""), None, Some("RU")] {
        for path in [MESSAGES, COUNT] {
            let told = caller.in_country(bad).ask(path, &messages("halo")).await;
            assert_eq!(told.refusal(), (403, "country_not_supported".to_owned()), "{bad:?} {path}");
        }
        assert_eq!(caller.in_country(bad).get("/v1/models").await.status, 403, "{bad:?}");
    }
    assert_eq!(shop.maker().seen().len(), calls);
    shop.is_clean().await;
}

#[tokio::test]
async fn e19_every_switch_ends_running_answers_on_both_servers_and_holds_for_the_next_ones() {
    let shop = Shop::open().await;
    let green = shop.second_instance().await;
    let callers = [Slot::Blue, green].map(|slot| shop.caller_at(slot, &shop.caller.key));
    let key = shop.caller.key.id.to_string();
    let mut longest = Duration::ZERO;
    for (what, status, code) in [
        (vec!["all"], 503, "service_paused"),
        (vec!["customer", "rina"], 403, "account_on_hold"),
        (vec!["key", key.as_str()], 403, "key_blocked"),
        (vec!["model", "small-1"], 503, "model_paused"),
        (vec!["provider", "Maker"], 503, "model_unavailable"),
        (vec!["country", "ID"], 403, "country_not_supported"),
    ] {
        let mut running = Vec::new();
        for caller in &callers {
            shop.maker().next(Answer::text("satu dua tiga").hang_after(4));
            let mut answer = caller.post(MESSAGES, &streamed(messages("halo"))).send().await.unwrap();
            read_until(&mut answer, "satu").await;
            running.push((answer, shop.maker().last()));
        }
        let set = [&["switch", "set"], what.as_slice(), &["--reason", "for a test", "--stop-running"]].concat();
        shop.say(green, &set).await;
        let begin = Instant::now();
        for (answer, call) in running {
            let told = tokio::time::timeout(PATIENCE, Told::read(answer)).await.expect("it ends");
            assert!(!told.broken && told.text.contains("event: error"), "{what:?}: {}", told.text);
            assert_eq!(shop.row(told.id()).await.state, "stopped", "{what:?}");
            assert_eq!(call.ended_within(PATIENCE).await, End::ClientLeft, "{what:?}");
        }
        longest = longest.max(begin.elapsed());
        for caller in &callers {
            for path in [MESSAGES, COUNT] {
                let told = caller.ask(path, &messages("halo")).await;
                assert_eq!(told.refusal(), (status, code.to_owned()), "{what:?} {path}");
            }
        }
        let lift = [&["switch", "lift"], what.as_slice(), &["--reason", "the test is over"]].concat();
        shop.say(Slot::Blue, &lift).await;
        for caller in &callers {
            eventually(PATIENCE, || async { caller.ask(MESSAGES, &messages("halo")).await.status == 200 }).await;
        }
    }
    println!("two running answers had ended and were settled at most {longest:.1?} after the switch was set");
    assert!(longest < Duration::from_secs(10), "{longest:?}");
    shop.is_clean().await;
}

#[tokio::test]
async fn e19_a_switch_without_a_stop_lets_answers_end() {
    let shop = Shop::open().await;
    let gate = Gate::new();
    shop.maker().next(Answer::text("satu dua tiga").gate_after(4, &gate));
    let answer = shop.caller.post(MESSAGES, &streamed(messages("halo"))).send().await.unwrap();
    gate.reached().await;
    let set = ["switch", "set", "all", "--reason", "for a test", "--public", "We are back at noon.", "--minutes", "5"];
    shop.say(Slot::Blue, &set).await;
    let told = shop.ask(MESSAGES, &messages("halo")).await;
    assert_eq!(told.refusal(), (503, "service_paused".to_owned()));
    assert!(told.message().contains("We are back at noon."), "{}", told.message());
    gate.open();
    assert!(Told::read(answer).await.text.contains("message_stop"));
    // It lifts itself.
    shop.advance(Duration::from_secs(5 * 60 + 1)).await;
    eventually(PATIENCE, || async { shop.ask(MESSAGES, &messages("halo")).await.status == 200 }).await;
    shop.is_clean().await;
}
