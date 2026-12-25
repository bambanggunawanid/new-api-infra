//! Everything a provider can do wrong, seen from outside the finished server (E14).

use std::time::Duration;

use blance_e2e::{PATIENCE, Told, messages, read_until, streamed};
use blance_testkit::{Answer, ApiError, End, Gate, eventually};

use crate::{CHAT, MESSAGES, RESPONSES, RP, Shop, formats, tells_nothing_about_the_owner};

/// How a broken stream has to end so that each family of SDKs notices.
#[track_caller]
fn ends_with_an_error(path: &str, told: &Told) {
    assert!(!told.broken, "a stream ends in an orderly way, with an error in it");
    let events = told.events();
    let last = events.last().unwrap_or_else(|| panic!("nothing in {}", told.text));
    assert!(last.1["error"]["message"].is_string(), "{}", told.text);
    for end in ["message_stop", "[DONE]", "response.completed"] {
        assert!(!told.text.contains(end), "{path}: {}", told.text);
    }
    match path {
        MESSAGES => assert_eq!(last.0, "error"),
        CHAT => {}
        _ => {
            let failed = &events[events.len() - 2];
            assert_eq!(
                (failed.0.as_str(), failed.1["response"]["status"].as_str()),
                ("response.failed", Some("failed"))
            );
            assert!(failed.1["response"]["usage"].is_object());
        }
    }
}

#[tokio::test]
async fn e14_a_stream_that_breaks_after_any_event_ends_with_an_error_and_a_fair_charge() {
    let shop = Shop::open().await;
    for (path, body) in formats() {
        let body = streamed(body);
        shop.maker().next(Answer::text("satu dua tiga"));
        let events = shop.ask(path, &body).await.events().len();
        assert!(events >= 5);
        for at in 0..=events {
            shop.maker().next(Answer::text("satu dua tiga").cut_after(at));
            let told = shop.ask(path, &body).await;
            let row = shop.row(told.id()).await;
            let what = format!("{path} after {at}: {row:?} {}", told.text);
            tells_nothing_about_the_owner(&told);
            match row.state.as_str() {
                "ok" => assert!(at + 1 >= events || path == CHAT && row.estimated, "{what}"),
                "failed" => {
                    assert_eq!(row.cost, RP(0), "{what}");
                    assert!(!told.text.contains("satu"), "{what}");
                }
                "cut" => {
                    ends_with_an_error(path, &told);
                    assert!(told.text.contains("What had arrived until then is charged."), "{what}");
                    assert!(row.cost > RP(0) && row.cost <= RP(38), "{what}");
                    // The input as it was reported at the start, and at least every word that was delivered.
                    let words = ["satu", "dua", "tiga"].iter().filter(|word| told.text.contains(**word)).count();
                    assert!(path != MESSAGES || row.input == 25, "{what}");
                    assert!(row.output >= i64::try_from(words).unwrap() && row.output <= 13, "{what}");
                }
                other => panic!("{other}: {what}"),
            }
        }
        // Errors that come as events of the stream.
        for at in [2, 6] {
            shop.maker().next(Answer::text("satu dua tiga empat").error_after(at, ApiError::internal()));
            let told = shop.ask(path, &body).await;
            tells_nothing_about_the_owner(&told);
            if told.text.contains("satu") {
                ends_with_an_error(path, &told);
                assert_eq!(shop.row(told.id()).await.state, "cut", "{path}");
            } else {
                assert_eq!(shop.row(told.id()).await.sums(), ("failed", 0, 0, 0), "{path}");
            }
        }
        // Whole, but without its numbers: counted by us, never free.
        shop.maker().next(Answer::text("satu dua tiga").without_usage());
        let told = shop.ask(path, &body).await;
        let row = shop.row(told.id()).await;
        assert_eq!((told.status, row.state.as_str(), row.estimated), (200, "ok", true), "{path}: {row:?}");
        assert!(row.cost > RP(0) && row.cost < row.hold_first, "{row:?}");
    }
    shop.is_clean().await;
}

#[tokio::test]
async fn e14_every_status_of_a_provider_is_told_in_our_words_and_502_and_504_never_leave() {
    let shop = Shop::open().await;
    for (path, body) in formats() {
        let busy = if path == MESSAGES { 529 } else { 503 };
        for (error, status, code) in [
            (ApiError::invalid("messages: at least one message is required"), 400, None),
            (ApiError::with_owner_ids(), 400, None),
            (ApiError::rate_limited(7), busy, Some("provider_busy")),
            (ApiError::overloaded(), busy, Some("provider_busy")),
            (ApiError::internal(), 503, Some("provider_unreachable")),
        ] {
            // Whoever did not take a request is asked once more, so the answer comes twice.
            for _ in 0..2 {
                shop.maker().next(Answer::error(error.clone()));
            }
            let told = shop.ask(path, &body).await;
            shop.maker().reset();
            assert_eq!(told.status, status, "{path} {}: {}", error.message, told.text);
            tells_nothing_about_the_owner(&told);
            if let Some(code) = code {
                assert_eq!(told.refusal().1, code, "{path} {}", error.message);
            }
            assert_eq!(shop.row(told.id()).await.sums(), ("failed", 0, 0, 0), "{path} {}", error.message);
        }
        for status in [502, 504, 520, 522, 524, 527] {
            for _ in 0..2 {
                shop.maker().next(Answer::edge_page(status));
            }
            let told = shop.ask(path, &body).await;
            shop.maker().reset();
            assert_eq!(told.status, 503, "{path} {status}: {}", told.text);
            assert!(!told.text.contains('<') && told.json()["error"]["message"].is_string());
            tells_nothing_about_the_owner(&told);
        }
    }
    shop.stack.is_clean().await;
}

#[tokio::test]
async fn e14_trouble_with_the_owner_s_account_hides_itself_and_one_customer_s_trouble_is_his_alone() {
    let shop = Shop::open().await;
    let ben = shop.customer("ben").await;
    let other = shop.caller(&shop.db.key(&ben.buyer).await);
    let model = shop.maker();

    // A stream of somebody else runs all the time.
    let gate = Gate::new();
    model.next(Answer::text("satu dua tiga empat lima").gate_after(4, &gate));
    let mut calm = other.post(MESSAGES, &streamed(messages("halo"))).send().await.unwrap();
    read_until(&mut calm, "satu").await;

    // The provider refuses the content of one customer, many times.
    for _ in 0..8 {
        model.next(Answer::error(ApiError::content_refused()));
        let told = shop.ask(MESSAGES, &messages("halo")).await;
        assert_eq!(told.refusal(), (403, "provider_refused".to_owned()), "{}", told.text);
        tells_nothing_about_the_owner(&told);
        assert_eq!(shop.row(told.id()).await.sums(), ("failed", 0, 0, 0));
    }
    assert_eq!(other.ask(MESSAGES, &messages("halo")).await.status, 200, "nobody else feels it");
    // And the stream that ran all the time goes on to its end.
    gate.open();
    let calm = Told::read(calm).await;
    assert!(!calm.broken && calm.text.contains("lima") && calm.text.contains("message_stop"), "{}", calm.text);
    assert_eq!(shop.sums(&calm).await, ("ok".to_owned(), 25, 5, 30));

    // The owner's credit is used up, the key is refused: the customer hears only that the model is not there.
    for error in [ApiError::balance_too_low(), ApiError::own_spend_limit(), ApiError::organization_on_hold()] {
        model.next(Answer::error(error.clone()));
        let told = shop.ask(MESSAGES, &messages("halo")).await;
        assert_eq!(told.refusal(), (503, "model_unavailable".to_owned()), "{}: {}", error.message, told.text);
        assert_eq!(told.header("x-should-retry"), Some("false"));
        tells_nothing_about_the_owner(&told);
        // The provider rests for a while: it is not asked for anybody, so nobody runs into the same trouble.
        let calls = model.seen().len();
        assert_eq!(other.ask(MESSAGES, &messages("halo")).await.refusal(), (503, "model_unavailable".to_owned()));
        assert_eq!(model.seen().len(), calls, "{}", error.message);
        // It is asked again later.
        eventually(PATIENCE, || async {
            shop.advance(Duration::from_secs(16 * 60)).await;
            other.ask(MESSAGES, &messages("halo")).await.status == 200
        })
        .await;
    }
    let told = "SELECT count(*) FROM outbox WHERE kind = 'provider_tripped'";
    assert!(shop.db.one::<i64>(told).await > 0, "the operators hear of it");
    shop.is_clean().await;
}

#[tokio::test]
async fn e14_a_provider_that_falls_silent_for_300_seconds_is_given_up_in_every_format() {
    let shop = Shop::open().await;
    for (path, body) in formats() {
        // Responses has more events before the first word.
        let words = if path == RESPONSES { 6 } else { 4 };
        shop.maker().next(Answer::text("satu dua tiga").hang_after(words));
        let mut answer = shop.caller.post(path, &streamed(body)).send().await.unwrap();
        let mut before = read_until(&mut answer, "satu").await;
        shop.advance(Duration::from_secs(290)).await;
        // Until then it is bridged with signs of life.
        before.push_str(&read_until(&mut answer, "ping").await);
        assert!(before.contains(if path == MESSAGES { "event: ping" } else { ": ping" }), "{before}");
        assert!(!before.contains("\"error\":{"), "{path}: 290 seconds are not too long: {before}");
        shop.advance(Duration::from_secs(20)).await;
        let mut told = tokio::time::timeout(PATIENCE, Told::read(answer)).await.expect("it ends");
        told.text.insert_str(0, &before);
        ends_with_an_error(path, &told);
        let row = shop.row(told.id()).await;
        assert_eq!(
            (row.state.as_str(), row.error_code.as_deref()),
            ("cut", Some("provider_timeout")),
            "{path}: {row:?}"
        );
        assert_eq!(shop.maker().last().ended_within(PATIENCE).await, End::ClientLeft, "{path}: the provider is let go");
    }
    shop.is_clean().await;
}

#[tokio::test]
async fn e14_a_provider_that_never_answers_a_stream_costs_nothing_and_the_customer_is_not_left_in_the_dark() {
    let shop = Shop::open().await;
    for (path, body) in formats() {
        shop.maker().next(Answer::hang());
        let sent = tokio::spawn(shop.caller.post(path, &streamed(body)).send());
        shop.running(1).await;
        eventually(PATIENCE, || async { shop.maker().seen().last().is_some_and(|call| call.path == path) }).await;
        // Nobody on the way waits longer than 125 seconds for a first byte: after 90 the answer begins.
        shop.advance(Duration::from_secs(91)).await;
        let mut answer = tokio::time::timeout(PATIENCE, sent).await.expect("the answer begins").unwrap().unwrap();
        assert_eq!(answer.status(), 200, "{path}");
        let before = read_until(&mut answer, "ping").await;
        assert!(!before.contains("\"error\":{"), "{path}: {before}");
        shop.advance(Duration::from_secs(215)).await;
        let mut told = tokio::time::timeout(PATIENCE, Told::read(answer)).await.expect("it ends");
        told.text.insert_str(0, &before);
        ends_with_an_error(path, &told);
        let row = shop.row(told.id()).await;
        assert_eq!((row.sums(), row.error_code.as_deref()), (("failed", 0, 0, 0), Some("provider_timeout")), "{path}");
    }
    shop.is_clean().await;
}
