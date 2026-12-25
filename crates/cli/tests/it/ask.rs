//! One question: pipes, files, what it costs, and answers that do not come to their end.

use blance_money::Micros;
use blance_shapes::{ApiError, Code, ErrorDetail, ModelCard, Page, Receipt, RequestState};
use serde_json::Value;

use crate::common::{NoPause, cut, error, facts, json, text};
use crate::house::{ANSWER, House, Person, answer, files_below, pieces, sample};

fn sent(house: &House, at: usize) -> Value {
    house.stand.seen("POST /v1/messages")[at].json()
}

/// The receipt of the request with the number that the stand-in gives to every answer.
fn cost(house: &House, state: RequestState, cost: i64) {
    house.stand.on(&format!("GET /api/v1/requests/{}", facts::REQUEST), move |_| {
        let mut receipt: Receipt = facts::receipt(facts::REQUEST, state);
        receipt.request.cost_idr_micro = Micros::new(cost);
        json(200, &receipt)
    });
}

/// The beginning of an answer with its number, and then the connection breaks.
fn broken(words: &'static str) -> axum::response::Response {
    let mut response = cut("text/event-stream", pieces(words));
    response.headers_mut().insert("x-request-id", facts::REQUEST.parse().unwrap());
    response
}

#[tokio::test]
async fn an_answer_into_a_pipe_is_the_text_as_the_model_wrote_it() {
    let house = House::new().await;
    let ran = Person::signed_in(&house).run("ask Cara hemat?").await;
    assert_eq!(ran.err, "", "nothing is said to nobody");
    assert_eq!(ran.good(), format!("{ANSWER}\n"));
    let body = sent(&house, 0);
    assert_eq!(body["messages"], serde_json::json!([{"role": "user", "content": "Cara hemat?"}]));
    assert_eq!((body["model"].as_str(), body["max_tokens"].as_u64()), (Some("claude-haiku-5-5"), Some(16_000)));
}

#[tokio::test]
async fn on_a_terminal_the_answer_is_laid_out_and_the_cost_follows() {
    let house = House::new().await;
    let mut person = Person::signed_in(&house).at_terminal(60).plain();
    person.set("BLANCE_NO_UPDATE_CHECK", "1");
    let ran = person.run("ask Cara hemat?").await;
    let (screen, _) = crate::photo::screen(&ran.out, 60);
    insta::assert_snapshot!(screen.screen().contents());
    let end = ran.err.rsplit('\n').nth(1).unwrap();
    assert_eq!(end, "claude-haiku-5-5, 1.204 in, 312 out, Rp 6,00", "the model is named when nobody chose it");
    let ran = person.run("ask -m claude-haiku-5-5 -q Cara hemat?").await;
    assert_eq!(ran.err, "", "quiet");
    let raw = person.run("ask --raw Cara hemat?").await;
    assert_eq!(raw.out, format!("{ANSWER}\n"));
}

#[tokio::test]
async fn standard_input_follows_the_question() {
    let house = House::new().await;
    let mut person = Person::signed_in(&house);
    person.typed = "error[E0308]: mismatched types\n".into();
    person.run_words(&["ask", "What does", "this mean?"]).await.good();
    assert_eq!(sent(&house, 0)["messages"][0]["content"], "What does this mean?\n\nerror[E0308]: mismatched types");
    person.run("ask").await.good();
    assert_eq!(sent(&house, 1)["messages"][0]["content"], "error[E0308]: mismatched types");
    person.typed.clear();
    let none = person.run("ask").await;
    assert_eq!((none.code, none.err.lines().next()), (2, Some("Error: There is no question.")));
}

#[tokio::test]
async fn files_go_along_and_wrong_ones_stop_before_anything_is_sent() {
    let house = House::new().await;
    house.stand.on("GET /api/v1/models", |_| {
        let mut models: Vec<ModelCard> = sample("models");
        models.iter_mut().filter(|card| card.id == "deepseek-chat").for_each(|card| card.input = vec!["text".into()]);
        json(200, &Page::whole(models))
    });
    let person = Person::signed_in(&house);
    std::fs::write(person.home("a.txt"), "forty-two").unwrap();
    std::fs::write(person.home("a.png"), b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR").unwrap();
    let (words, picture) = (person.home("a.txt"), person.home("a.png"));
    let ran = person.run_words(&["ask", "Read this", "-f", words.to_str().unwrap()]).await;
    ran.good();
    assert!(sent(&house, 0)["messages"][0]["content"].to_string().contains("forty-two"));
    let ran = person.run_words(&["ask", "Look", "-m", "deepseek-chat", "-f", picture.to_str().unwrap()]).await;
    assert_eq!(ran.code, 2, "{ran:?}");
    assert!(
        ran.err
            .starts_with("Error: deepseek-chat cannot read pictures, so a.png was not sent.\nSee which models can: ")
    );
    assert_eq!(person.run("ask hi -f /nowhere/x").await.code, 2);
    assert_eq!(house.stand.seen("POST /v1/messages").len(), 1);
}

#[tokio::test]
async fn json_has_the_answer_and_its_cost() {
    let house = House::new().await;
    let told = Person::signed_in(&house).run("ask --json Cara hemat? --no-save").await.json();
    assert_eq!(told["text"], ANSWER);
    assert_eq!((told["cost_idr_micro"].as_i64(), told["stop_reason"].as_str()), (Some(5_995_140), Some("end_turn")));
    assert_eq!(told["usage"], serde_json::json!({"input_tokens": 1204, "output_tokens": 312}));
    assert_eq!(told["conversation"], Value::Null);
}

#[tokio::test]
async fn a_conversation_goes_on_and_nothing_is_kept_when_nobody_wants_it() {
    let house = House::new().await;
    let person = Person::signed_in(&house);
    person.run("ask Cara hemat?").await.good();
    person.run("ask -c continue").await.good();
    let turns = sent(&house, 1)["messages"].as_array().unwrap().clone();
    assert_eq!(turns.len(), 3, "question, answer, question");
    assert_eq!(turns[2]["content"], "continue");
    let kept = || files_below(&person.home(".local/share/blance/conversations"));
    assert_eq!(kept().len(), 1, "one conversation");
    person.run("ask --no-save hi").await.good();
    person.run("config set save_history false").await.good();
    person.run("ask hi").await.good();
    assert_eq!(kept().len(), 1);
    let ran = person.run("ask --resume 1999 hi").await;
    assert_eq!(ran.err, "Error: There is no conversation 1999.\nSee them all: blance history\n");
}

#[tokio::test]
async fn the_most_it_may_cost_makes_the_answer_shorter() {
    let house = House::new().await;
    house.stand.on("POST /v1/messages/count_tokens", |_| json(200, &serde_json::json!({"input_tokens": 1000})));
    let mut person = Person::signed_in(&house);
    person.term.error = true;
    person.set("NO_COLOR", "1");
    let ran = person.run("ask hi --max-cost 100").await;
    // About 16.300 for a million tokens of input and 81.500 for a million of output.
    let longest = sent(&house, 0)["max_tokens"].as_u64().unwrap();
    assert!((700..1100).contains(&longest), "{longest}");
    assert!(ran.err.contains("tokens at most, so that it costs no more than Rp 100."), "{ran:?}");
    let ran = person.run("ask hi --max-cost 1").await;
    assert_eq!(ran.code, 3, "{ran:?}");
    assert!(ran.err.starts_with("Error: The question alone costs up to Rp "), "{ran:?}");
    assert_eq!(house.stand.seen("POST /v1/messages").len(), 1, "nothing was sent");
    person.run("ask hi --max-tokens 7").await.good();
    assert_eq!(sent(&house, 1)["max_tokens"], 7);
}

#[tokio::test]
async fn too_little_credit_says_where_to_get_it() {
    let house = House::new().await;
    let page = house.stand.origin().at("/app/money");
    house.stand.on("POST /v1/messages", move |_| {
        let detail = ErrorDetail { url: Some(page.clone()), fitting_max_tokens: Some(1200), ..ErrorDetail::default() };
        error(&ApiError {
            detail,
            ..ApiError::with(Code::BalanceExhausted, "Rp 1.200 is free. This request could cost up to Rp 1.900.")
        })
    });
    let ran = Person::signed_in(&house).run("ask hi").await;
    assert_eq!(ran.code, 3);
    let page = house.stand.origin().at("/app/money");
    let says = format!(
        "Error: Rp 1.200 is free. This request could cost up to Rp 1.900.\nAdd credit: {page}\nOr ask with --max-tokens 1200\n"
    );
    assert_eq!(ran.err, says);
}

#[tokio::test]
async fn an_answer_that_breaks_off_says_what_was_paid_and_how_to_go_on() {
    let house = House::new().await;
    house.stand.on("POST /v1/messages", |_| broken("One two three four"));
    cost(&house, RequestState::Left, 8_400_000);
    let person = Person::signed_in(&house);
    let ran = person.run("ask hi").await;
    assert_eq!(ran.code, 5, "{ran:?}");
    assert_eq!(ran.out, "One two three four\n", "what arrived is there");
    let port = house.stand.port;
    let says = format!(
        "Error: The answer was cut off after 4 words. The connection to 127.0.0.1:{port} broke. You paid Rp 8,40 for them.\n\
         Go on: blance ask -c \"continue\"\n"
    );
    assert_eq!(ran.err, says);
    let kept = person.run("history --json").await.json();
    assert_eq!(kept["data"][0]["cost_idr_micro"], 8_400_000, "the history knows the cost too");
}

#[tokio::test]
async fn a_question_that_broke_before_its_number_came_shows_the_way_to_the_page() {
    let house = House::new().await;
    // A page of something between us and the server, which may have passed the question on.
    house.stand.on("POST /v1/messages", |_| crate::common::text(502, "text/html", "<h1>Bad Gateway</h1>"));
    let ran = Person::signed_in(&house).run("ask hi").await;
    let page = house.stand.origin().at("/app/requests");
    let says = format!("What it cost is not known here. The page Requests shows it: {page}\n");
    assert!(ran.err.contains(&says), "{ran:?}");
    assert_eq!(house.stand.seen("POST /v1/messages").len(), 1, "it is not paid twice");
}

#[tokio::test]
async fn a_cost_that_is_not_known_yet_is_found_later() {
    let house = House::new().await;
    house.stand.once("POST /v1/messages", |_| broken("One two"));
    cost(&house, RequestState::Running, 0);
    let person = Person { pause: NoPause::default(), ..Person::signed_in(&house) };
    let ran = person.run("ask hi").await;
    assert!(ran.err.contains(&format!("Look later: blance request {}", facts::REQUEST)), "{ran:?}");
    cost(&house, RequestState::Left, 5_000_000);
    person.run("ask -c continue").await.good();
    let kept = person.run("history --json").await.json();
    assert_eq!(kept["data"][0]["cost_idr_micro"], 5_000_000 + 5_995_140, "both answers");
}

#[tokio::test]
async fn a_refused_question_costs_nothing_and_is_not_repeated() {
    let house = House::new().await;
    house.stand.on("POST /v1/messages", |_| error(&ApiError::new(Code::KeyCap)));
    let ran = Person::signed_in(&house).run("ask hi --json").await;
    assert_eq!((ran.code, ran.out.as_str()), (3, ""));
    let told: Value = serde_json::from_str(&ran.err).unwrap();
    assert_eq!(told["error"]["code"], "api_key_spend_limit_exceeded");
    assert_eq!(house.stand.seen("POST /v1/messages").len(), 1);
}

#[tokio::test]
async fn an_answer_that_stops_early_says_why() {
    let house = House::new().await;
    house.stand.on("POST /v1/messages", |_| {
        let mut response = text(200, "text/event-stream", answer("A").replace("end_turn", "max_tokens"));
        response.headers_mut().insert("x-blance-max-tokens", 312.into());
        response
    });
    let ran = Person::signed_in(&house).run("ask hi").await;
    assert_eq!(
        ran.err,
        "The answer stops at 312 tokens, because the credit or the cap does not cover more.\nGo on: blance ask -c \"continue\"\n"
    );
    house.stand.on("POST /v1/messages", |_| text(200, "text/event-stream", answer("A").replace("end_turn", "refusal")));
    assert_eq!(Person::signed_in(&house).run("ask hi").await.err, "The model declined to go on.\n");
}

#[tokio::test]
async fn a_model_that_does_not_exist_costs_no_request() {
    let house = House::new().await;
    let ran = Person::signed_in(&house).run("ask -m claude-hiku-5-5 hi").await;
    assert_eq!((ran.code, ran.err.lines().last()), (1, Some("Did you mean claude-haiku-5-5?")));
    assert!(house.stand.seen("POST /v1/messages").is_empty());
}

#[tokio::test]
async fn the_second_question_needs_one_request_only() {
    let house = House::new().await;
    let person = Person::signed_in(&house);
    person.run("ask hi").await.good();
    person.run("ask hi").await.good();
    assert_eq!(house.stand.seen("GET /api/v1/models").len(), 1, "models are remembered for a day");
    assert!(house.stand.seen("GET /.well-known/blance.json").is_empty(), "the sign-in knows the address");
    person.clock.advance(std::time::Duration::from_secs(25 * 3600));
    person.run("ask hi").await.good();
    assert_eq!(house.stand.seen("GET /api/v1/models").len(), 2);
}

#[tokio::test]
async fn the_key_of_the_environment_pays_first() {
    let house = House::new().await;
    house.stand.on("GET /v1/models", |_| json(200, &serde_json::json!({"data": [{"id": "m"}]})));
    let mut person = Person::signed_in(&house);
    person.set("BLANCE_API_KEY", "sk-blc-other");
    person.set("BLANCE_MODEL", "m");
    person.run("ask hi").await.good();
    let asked = &house.stand.seen("POST /v1/messages")[0];
    assert!(format!("{:?}", asked.headers).contains("sk-blc-other"));
    assert_eq!(asked.json()["model"], "m");
}

#[tokio::test]
async fn escape_codes_in_an_answer_do_nothing() {
    let house = House::new().await;
    house.stand.on("POST /v1/messages", |_| {
        text(200, "text/event-stream", answer("a\u{1b}]0;owned\u{7}b\u{1b}]52;c;AAAA\u{7}c\u{202e}d"))
    });
    for words in ["ask hi", "ask hi --raw"] {
        let out = Person::signed_in(&house).at_terminal(80).plain().run(words).await.good();
        let left = out.replace("\u{1b}[1A\r\u{1b}[J", "");
        assert!(!left.contains(['\u{1b}', '\u{7}', '\u{202e}']), "{out:?}");
    }
}

#[tokio::test]
async fn a_computer_that_was_removed_on_the_website_has_to_sign_in_again() {
    let house = House::new().await;
    house.stand.on("POST /v1/messages", |_| error(&ApiError::new(Code::InvalidApiKey)));
    let ran = Person::signed_in(&house).run("ask hi").await;
    assert_eq!(ran.code, 4);
    assert_eq!(
        ran.err,
        "Error: This API key is not valid.\nSign in again with `blance login`, or check BLANCE_API_KEY.\n"
    );
}

#[tokio::test]
async fn a_key_goes_only_to_the_address_of_the_sign_in() {
    let house = House::new().await;
    let mut person = Person::signed_in(&house);
    person.install("claude", "");
    let mut info = facts::site_info(house.stand.port);
    info.api_base = "http://127.0.0.1:1".into();
    house.stand.on("GET /.well-known/blance.json", move |_| json(200, &info));
    person.run("ask hi").await.good();
    for words in ["setup claude --yes", "setup claude --print", "run claude"] {
        let ran = person.run(words).await;
        assert_eq!(ran.code, 4, "{ran:?}");
        assert!(ran.err.contains("now uses another address for model requests than when you signed in."), "{ran:?}");
    }
    assert!(person.run("doctor").await.out.contains("problem  Address: "));
}
