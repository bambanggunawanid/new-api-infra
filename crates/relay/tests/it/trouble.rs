//! Everything a provider can do wrong. The customer hears our words, pays by the rule, and learns nothing about the owner
//! (E14).

use std::time::Duration;

use blance_testkit::{Answer, ApiError, End, Endpoint, OWNER_HEADERS, eventually};
use serde_json::Value;

use crate::world::{PATIENCE, RP, Shop, Told, chat, formats, message, shop_for, streamed};

/// Words that only the owner may read.
const OWNER_WORDS: &[&str] =
    &["Owner", "owner", "org-", "org_", "proj_", "wrkspc_", "Maker One", "billing", "Anthropic", "OpenAI", "127.0.0.1"];

fn tells_nothing_about_the_owner(told: &Told) {
    for word in OWNER_WORDS {
        assert!(!told.text.contains(word), "{word} in {}", told.text);
    }
    for (name, value) in OWNER_HEADERS {
        assert!(!told.headers.contains_key(*name), "{name}");
        assert!(!told.headers.values().any(|v| v.to_str().is_ok_and(|v| v == *value)), "{name}");
    }
    assert!(![502, 504].contains(&told.status) && !(520..=527).contains(&told.status));
}

/// Makes the provider usable again after it was closed for trouble with the owner's account.
async fn next_quarter(shop: &Shop) {
    shop.world.db.later(Duration::from_secs(15 * 60 + 1));
    // The clock of the relay follows within some milliseconds.
    eventually(PATIENCE, async || shop.world.relay.health().providers[0].closed.is_none()).await;
}

// PAR-265, PAR-284
#[tokio::test]
async fn e14_no_error_about_the_owner_s_account_reaches_a_customer() {
    for (path, body) in formats() {
        let shop = shop_for(path).await;
        for error in ApiError::account_list() {
            for stream in [false, true] {
                let what = format!("{path} {stream} {}", error.message);
                shop.maker.next(Answer::error(error.clone()));
                let sent = if stream { streamed(body.clone()) } else { body.clone() };
                let told = shop.ask(path, &sent).await;
                assert_eq!((told.status, told.code().as_str()), (503, "model_unavailable"), "{what}: {}", told.text);
                assert_eq!(told.header("x-should-retry"), Some("false"), "{what}");
                tells_nothing_about_the_owner(&told);
                let row = shop.world.row(told.id).await;
                assert_eq!((row.sums(), row.http_status), (("failed", 0, 0, 0), Some(503)), "{what}");
                // The provider rests, so the next request does not even get a hold.
                let calls = shop.maker.paid_calls();
                let told = shop.ask(path, &sent).await;
                assert_eq!((told.status, shop.maker.paid_calls()), (503, calls), "{what}");
                next_quarter(&shop).await;
            }
        }
        // It is back: one good answer ends it.
        assert_eq!(shop.ask(path, &body).await.status, 200);
        let notices = "SELECT count(*) FROM outbox WHERE kind = 'provider_tripped'";
        assert!(shop.world.db.one::<i64>(notices).await > 0, "the operators were told");
        shop.world.is_clean().await;
    }
}

// PAR-265, PAR-266, PAR-269, PAR-276, PAR-284
#[tokio::test]
async fn e14_errors_about_the_request_pass_and_all_others_get_our_words() {
    for (path, body) in formats() {
        let shop = shop_for(path).await;
        let is_claude = path == "/v1/messages";
        let busy = if is_claude { 529 } else { 503 };
        // What the provider says, what the customer gets, its code when it is ours, whether the SDK should try again and
        // after how many seconds. Some SDKs would sleep for hours, so nobody is told more than 60.
        for (error, status, code, retry, after) in [
            (ApiError::invalid("messages: at least one message is required"), 400, None, Some("false"), None),
            (ApiError::prompt_too_long(), 400, None, Some("false"), None),
            (ApiError::too_large(), 413, None, Some("false"), None),
            (ApiError::unprocessable(), 422, None, Some("false"), None),
            (ApiError::rate_limited(7), busy, Some("provider_busy"), None, Some("7")),
            (ApiError::rate_limited(4_000), busy, Some("provider_busy"), Some("false"), Some("60")),
            (ApiError::slow_down(), busy, Some("provider_busy"), None, None),
            (ApiError::internal(), 503, Some("provider_unreachable"), None, None),
            (ApiError::timed_out(), 503, Some("provider_timeout"), None, None),
        ] {
            let what = format!("{path}: {} {after:?}", error.message);
            shop.maker.next(Answer::error(error.clone()));
            let told = shop.ask(path, &body).await;
            assert_eq!(told.status, status, "{what}: {}", told.text);
            tells_nothing_about_the_owner(&told);
            match code {
                Some(code) => assert_eq!(told.code(), code, "{what}"),
                None => assert_eq!(told.message(), error.message, "{what}"),
            }
            assert_eq!((told.header("x-should-retry"), told.header("retry-after")), (retry, after), "{what}");
            let row = shop.world.row(told.id).await;
            assert_eq!((row.sums(), row.http_status), (("failed", 0, 0, 0), Some(i64::from(status))), "{what}");
        }
        // Ids of the owner inside an error about the request are taken out, every other byte stays.
        shop.maker.next(Answer::error(ApiError::with_owner_ids()));
        let told = shop.ask(path, &body).await;
        assert_eq!(told.status, 400);
        assert!(told.text.contains("[removed]"), "{}", told.text);
        tells_nothing_about_the_owner(&told);
        shop.world.is_clean().await;
    }
}

#[tokio::test]
async fn e14_pages_of_a_proxy_and_redirects_never_pass() {
    for (path, body) in formats() {
        let shop = shop_for(path).await;
        for status in [502, 504, 520, 521, 522, 523, 524, 525, 526, 527] {
            // 502 gets a second attempt, so the page comes twice.
            shop.maker.next(Answer::edge_page(status));
            shop.maker.next(Answer::edge_page(status));
            let told = shop.ask(path, &body).await;
            assert_eq!(told.status, 503, "{status}: {}", told.text);
            assert!(!told.text.contains('<') && told.json()["error"]["message"].is_string());
            tells_nothing_about_the_owner(&told);
            shop.maker.reset();
        }
        shop.maker.next(Answer::redirect(307, "https://example.com/v1/messages"));
        let told = shop.ask(path, &body).await;
        assert_eq!((told.status, told.header("location")), (503, None));
        eventually(PATIENCE, async || {
            shop.world.db.one::<i64>("SELECT count(*) FROM outbox WHERE dedupe_key LIKE 'redirect:%'").await == 1
        })
        .await;
        // A page with the status 200 is no answer either.
        shop.maker.next(Answer::raw(200, "text/html", "<html>org-Owner</html>"));
        let told = shop.ask(path, &body).await;
        assert_eq!(told.status, 503);
        tells_nothing_about_the_owner(&told);
    }
}

/// The last frames of a broken stream, as each family of SDKs needs them.
fn ends_with_an_error(path: &str, told: &Told) -> Value {
    assert!(!told.broken, "a stream ends in an orderly way, with an error in it");
    let events = told.events();
    let last = events.last().unwrap_or_else(|| panic!("nothing in {}", told.text));
    assert!(last.1["error"]["message"].is_string(), "{}", told.text);
    match path {
        "/v1/messages" => {
            assert_eq!(last.0, "error");
            assert!(!told.text.contains("message_stop"), "{}", told.text);
        }
        "/v1/chat/completions" => assert!(!told.text.contains("[DONE]"), "{}", told.text),
        _ => {
            let failed = &events[events.len() - 2];
            assert_eq!(
                (failed.0.as_str(), failed.1["response"]["status"].as_str()),
                ("response.failed", Some("failed"))
            );
            assert!(failed.1["response"]["usage"].is_object() && failed.1["response"]["error"]["code"].is_string());
            assert!(!told.text.contains("response.completed"));
        }
    }
    last.1["error"].clone()
}

// PAR-272
#[tokio::test]
async fn e14_a_stream_that_is_cut_at_any_event_ends_with_an_error_and_a_fair_charge() {
    for (path, body) in formats() {
        let shop = shop_for(path).await;
        shop.maker.next(Answer::text("satu dua tiga"));
        let events = shop.ask(path, &streamed(body.clone())).await.events().len();
        assert!(events >= 5);
        for at in 0..=events {
            for how in ["cut", "end"] {
                let answer = Answer::text("satu dua tiga");
                shop.maker.next(if how == "cut" { answer.cut_after(at) } else { answer.end_after(at) });
                let told = shop.ask(path, &streamed(body.clone())).await;
                let row = shop.world.row(told.id).await;
                let what = format!("{path} {how} after {at}: {row:?} {}", told.text);
                tells_nothing_about_the_owner(&told);
                match row.state.as_str() {
                    // Everything was there but the connection's own end. In the Chat format a reason to stop is an end,
                    // also when the numbers after it are missing.
                    "ok" => {
                        let is_all = row.sums() == ("ok", 25, 3, 28);
                        assert!(at + 1 >= events && is_all || path.contains("chat") && row.estimated, "{what}");
                    }
                    "failed" => {
                        // Nothing readable had arrived: free, and an error with a real status if there was still time.
                        assert_eq!(row.cost, RP(0), "{what}");
                        assert!(told.status == 503 || told.status == 200, "{what}");
                        assert!(!told.text.contains("satu"), "{what}");
                        if told.status == 200 {
                            ends_with_an_error(path, &told);
                        }
                    }
                    "cut" => {
                        let error = ends_with_an_error(path, &told);
                        assert!(told.text.contains("satu"), "{what}");
                        assert!(
                            error["message"].as_str().unwrap().ends_with("What had arrived until then is charged.")
                        );
                        assert!(row.cost > RP(0) && row.cost <= RP(38) && (row.estimated || row.output == 3), "{what}");
                    }
                    other => panic!("{other}: {what}"),
                }
            }
        }
        shop.world.is_clean().await;
    }
}

#[tokio::test]
async fn e14_a_stream_that_is_cut_inside_an_event_ends_with_an_error_that_can_be_read() {
    for (path, body) in formats() {
        let shop = shop_for(path).await;
        shop.maker.next(Answer::text("satu dua tiga"));
        let length = shop.ask(path, &streamed(body.clone())).await.text.len();
        for bytes in (1..length).step_by(length / 50 + 1) {
            shop.maker.next(Answer::text("satu dua tiga").cut_at_byte(bytes));
            let told = shop.ask(path, &streamed(body.clone())).await;
            let what = format!("{path} cut at {bytes}: {}", told.text);
            assert!(!told.broken, "{what}");
            if told.status == 200 && shop.world.row(told.id).await.state != "ok" {
                // Clients read every event as JSON. One that is broken hides the error behind it.
                for (_, event) in told.events() {
                    assert!(event.is_object(), "{what}");
                }
                ends_with_an_error(path, &told);
            }
        }
        shop.world.is_clean().await;
    }
}

#[tokio::test]
async fn e14_an_answer_that_breaks_in_the_middle_of_a_byte_sequence_is_no_answer() {
    for (path, body) in formats() {
        let shop = shop_for(path).await;
        for bytes in [0, 1, 40, 200] {
            shop.maker.next(Answer::text("satu dua tiga").cut_at_byte(bytes));
            let told = shop.ask(path, &body).await;
            assert_eq!(
                (told.status, told.code().as_str()),
                (503, "provider_unreachable"),
                "{path} {bytes}: {}",
                told.text
            );
            assert_eq!(shop.world.row(told.id).await.sums(), ("failed", 0, 0, 0));
        }
        shop.maker.next(Answer::lost());
        shop.maker.next(Answer::lost());
        let told = shop.ask(path, &body).await;
        assert_eq!(told.status, 503);
        assert_eq!(
            shop.maker.last().ended().await,
            End::Broken,
            "the request may have been worked on, so it went out once"
        );
        assert_eq!(shop.world.row(told.id).await.sums(), ("failed", 0, 0, 0));
        shop.world.is_clean().await;
    }
}

#[tokio::test]
async fn relay_5_6_an_answer_in_one_piece_that_never_came_is_free_and_stands_in_our_books() {
    // Converted answers are streams at the provider, so it has worked and will want its money. The customer has nothing.
    let claude = (Shop::open().await, "/v1/chat/completions", chat("m-1", "halo"));
    let gpt = (Shop::openai().await, "/v1/messages", message("m-1", "halo"));
    for (shop, path, body) in [claude, gpt] {
        for attempt in 0..3 {
            shop.maker.next(Answer::text(&"satu ".repeat(80)).cut_after(80));
            // The SDKs send a 503 again by themselves. Each try would be paid for nothing.
            let request = shop.post(path, &body).header("x-stainless-retry-count", attempt.to_string());
            let told = Told::read(request.send().await.unwrap()).await;
            assert_eq!((told.status, told.code().as_str()), (503, "provider_unreachable"), "{path}: {}", told.text);
            assert!(told.message().contains("You were not charged"), "{}", told.message());
            assert_eq!(shop.world.row(told.id).await.sums(), ("failed", 0, 0, 0), "{path}");
        }
        let sums = "SELECT sum(absorbed) || '|' || (min(provider_cost) > 30000000) FROM requests";
        assert_eq!(shop.world.db.one::<String>(sums).await, "0|1", "every try has cost us something");
        assert_eq!(shop.world.db.one::<i64>("SELECT max(strict_bound) FROM wallets").await, 0);
        shop.world.is_clean().await;
    }
}

#[tokio::test]
async fn e14_errors_inside_a_stream_are_told_in_our_words() {
    for (path, body) in formats() {
        let shop = shop_for(path).await;
        let busy = if path == "/v1/messages" { ApiError::overloaded() } else { ApiError::server_overloaded() };
        for (error, code) in [
            (busy, "provider_busy"),
            (ApiError::internal(), "provider_unreachable"),
            (ApiError::internal().as_bare_event(), "provider_unreachable"),
        ] {
            for at in [2, 5] {
                shop.maker.next(Answer::text("satu dua tiga empat").error_after(at, error.clone()));
                let told = shop.ask(path, &streamed(body.clone())).await;
                let row = shop.world.row(told.id).await;
                let what = format!("{path} {at} {}: {}", error.message, told.text);
                tells_nothing_about_the_owner(&told);
                assert_eq!(row.error_code.as_deref(), Some(code), "{what}");
                if told.text.contains("satu") {
                    ends_with_an_error(path, &told);
                    assert_eq!(row.state, "cut", "{what}");
                    assert!(row.cost > RP(0));
                } else {
                    assert_eq!((row.state.as_str(), row.cost), ("failed", RP(0)), "{what}");
                }
            }
        }
        shop.world.is_clean().await;
    }
    // The owner's account can also run dry in the middle.
    let shop = Shop::open().await;
    for error in ApiError::account_list() {
        shop.maker.next(Answer::text("satu dua tiga empat").error_after(5, error));
        let told = shop.ask("/v1/messages", &streamed(message("m-1", "halo"))).await;
        tells_nothing_about_the_owner(&told);
        ends_with_an_error("/v1/messages", &told);
        next_quarter(&shop).await;
    }
}

#[tokio::test]
async fn e14_an_error_in_an_unusual_place_is_told_in_our_words_too() {
    for (path, body) in formats() {
        let shop = shop_for(path).await;
        let error = match path {
            "/v1/messages" => r#"{"type":"error","error":{"type":"api_error","message":"pod of org-Owner1234567"}}"#,
            _ => r#"{"error":{"type":"server_error","message":"pod of org-Owner1234567","code":"server_error"}}"#,
        };
        // A whole answer that says 200 and is an error, and a stream whose last line has no end.
        for (kind, text) in
            [("application/json", error.to_owned()), ("text/event-stream", format!("event: error\ndata: {error}"))]
        {
            let is_stream = kind == "text/event-stream";
            shop.maker.next(Answer::raw(200, kind, text));
            let sent = if is_stream { streamed(body.clone()) } else { body.clone() };
            let told = shop.ask(path, &sent).await;
            tells_nothing_about_the_owner(&told);
            assert_eq!((told.status, told.code().as_str()), (503, "provider_unreachable"), "{path}: {}", told.text);
            assert_eq!(shop.world.row(told.id).await.sums(), ("failed", 0, 0, 0), "{path} {kind}");
        }
        shop.world.is_clean().await;
    }
}

#[tokio::test]
async fn e14_one_customer_s_trouble_is_not_the_others() {
    let shop = Shop::open().await;
    let other = shop.world.db.customer_with("ben", |new| new.credit = RP(100_000)).await;
    let other_key = shop.world.db.key(&other).await;
    for error in
        [ApiError::content_refused(), ApiError::key_forbidden(), ApiError::invalid("no"), ApiError::rate_limited(30)]
    {
        for _ in 0..7 {
            shop.maker.next(Answer::error(error.clone()));
            shop.ask("/v1/messages", &message("m-1", "x")).await;
        }
        let request = shop.world.post("/v1/messages", &other_key, &message("m-1", "halo"));
        assert_eq!(request.send().await.unwrap().status(), 200, "{}", error.message);
    }
    assert_eq!(shop.world.db.one::<String>("SELECT state FROM providers").await, "on");
}

#[tokio::test]
async fn e14_the_token_counter_has_the_same_manners() {
    let shop = Shop::open().await;
    let body = serde_json::json!({"model": "m-1", "messages": [{"role": "user", "content": "halo"}]});
    let ask = async |answer: Answer| {
        // Trouble with the owner's account closes the provider for a while, and a key is tried every ten seconds.
        next_quarter(&shop).await;
        shop.maker.next_for(Endpoint::CountTokens, answer);
        let told = shop.ask("/v1/messages/count_tokens", &body).await;
        tells_nothing_about_the_owner(&told);
        (told.status, told.code())
    };
    let answer = |status: u16, code: &str| (status, code.to_owned());
    for error in ApiError::account_list() {
        assert_eq!(ask(Answer::error(error.clone())).await, answer(503, "model_unavailable"), "{}", error.message);
    }
    for (error, status, code) in [
        (ApiError::rate_limited(7), 529, "provider_busy"),
        (ApiError::overloaded(), 529, "provider_busy"),
        (ApiError::internal(), 503, "provider_unreachable"),
        (ApiError::content_refused(), 403, "provider_refused"),
    ] {
        assert_eq!(ask(Answer::error(error.clone())).await, answer(status, code), "{}", error.message);
    }
    assert_eq!(ask(Answer::lost()).await, answer(503, "provider_unreachable"));
    // What it says about the request itself is for the customer.
    next_quarter(&shop).await;
    shop.maker.next_for(Endpoint::CountTokens, Answer::error(ApiError::invalid("messages: at least one message")));
    let told = shop.ask("/v1/messages/count_tokens", &body).await;
    assert_eq!((told.status, told.message().as_str()), (400, "messages: at least one message"));
    // A model it does not know, and then a key that died.
    assert_eq!(ask(Answer::error(ApiError::model_not_found("m-1"))).await, answer(503, "model_unavailable"));
    next_quarter(&shop).await;
    shop.maker.set_keys(&["another-key"]);
    assert_eq!(shop.ask("/v1/messages/count_tokens", &body).await.status, 503);
    assert_eq!(shop.world.db.one::<String>("SELECT state FROM providers").await, "tripped");
    assert_eq!(shop.world.db.one::<i64>("SELECT count(*) FROM requests").await, 0);
}
