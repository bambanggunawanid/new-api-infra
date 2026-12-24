//! Try and the estimator with odd input, at the cap, and next to the ledger.

use axum::http::Method;
use blance_money::Micros;
use blance_testkit::{Answer, Browser, Look, MockModel};

use crate::stage::{Agent, Got, Plan, Stage};

/// A customer with credit, a key and one model that answers.
pub async fn shop() -> (Stage, MockModel, Agent) {
    shop_of(Plan::default()).await
}

async fn shop_of(plan: Plan) -> (Stage, MockModel, Agent) {
    let stage = plan.open().await;
    let maker = MockModel::start().await;
    let provider = stage.db.provider("Maker One", &maker.url(), maker.key()).await;
    stage.db.model("m-1", provider).await;
    let budi = stage.customer("budi").await;
    stage.db.credit(budi.user, Micros::rupiah(500_000)).await;
    stage.db.key(&budi).await;
    let agent = stage.agent_of("budi").await;
    (stage, maker, agent)
}

async fn talk(agent: &mut Agent, stage: &Stage, body: &str) -> Got {
    let token = agent.get("/app/build/try").await.attr("#try input[name=_csrf]", "value").unwrap();
    let headers = [
        ("content-type", "application/json".to_owned()),
        ("origin", stage.url.clone()),
        ("sec-fetch-site", "same-origin".to_owned()),
        ("x-csrf-token", token),
    ];
    agent.ask(Method::POST, "/app/build/try/stream", &headers, Some(body)).await
}

/// Whatever a script sends: an answer or an error in words, never a broken page, and nothing larger than it may be.
#[tokio::test]
async fn try_answers_odd_bodies_with_an_error_and_never_breaks() {
    let (stage, maker, mut agent) = shop().await;
    maker.always(Answer::text("Yes."));
    let sized = |bytes: usize, letter: &str| {
        format!(r#"{{"model":"m-1","talk":[{{"role":"user","text":"{}"}}]}}"#, letter.repeat(bytes))
    };
    let asks = |more: &str| format!(r#"{{"model":"m-1"{more},"talk":[{{"role":"user","text":"x"}}]}}"#);
    for (what, body, status) in [
        ("empty", String::new(), 400),
        ("no talk", r#"{"model":"m-1"}"#.to_owned(), 400),
        ("empty talk", r#"{"model":"m-1","talk":[]}"#.to_owned(), 400),
        ("a role of ours", r#"{"model":"m-1","talk":[{"role":"system","text":"x"}]}"#.to_owned(), 400),
        ("an unknown model", r#"{"model":"nope","talk":[{"role":"user","text":"x"}]}"#.to_owned(), 404),
        ("a number that is no text", asks(r#","limit":100"#), 400),
        ("a limit in words", asks(r#","limit":"viele""#), 200),
        ("a limit of zero", asks(r#","limit":"0""#), 200),
        ("above 256 KB", sized(262_144, "x"), 413),
    ] {
        let got = talk(&mut agent, &stage, &body).await;
        assert_eq!(got.status, status, "{what}: {}", got.body);
    }
}

#[tokio::test]
async fn try_makes_one_key_for_two_tabs_and_stops_at_its_cap() {
    let (stage, maker, agent) = shop().await;
    maker.always(Answer::text("Hello there."));
    let body = r#"{"model":"m-1","limit":"100","talk":[{"role":"user","text":"x"}]}"#;
    let (mut a, mut b) = (agent.clone(), agent.clone());
    let (one, two) = tokio::join!(talk(&mut a, &stage, body), talk(&mut b, &stage, body));
    assert_eq!((one.status, two.status), (200, 200));
    assert_eq!(stage.db.one::<i64>("SELECT count(*) FROM api_keys WHERE kind = 'playground'").await, 1);
    let calls = maker.paid_calls();
    stage.db.sql("UPDATE api_keys SET cap = 1000000 WHERE kind = 'playground'").await;
    let got = talk(&mut a, &stage, body).await;
    assert_eq!((got.status, maker.paid_calls()), (402, calls));
    assert!(got.body.contains("api_key_spend_limit_exceeded"), "{}", got.body);
    stage.db.sql("UPDATE api_keys SET cap = 50000000000, state = 'paused' WHERE kind = 'playground'").await;
    let got = talk(&mut a, &stage, body).await;
    assert!(got.status == 403 && got.body.contains("key_paused"), "{}", got.body);
    // Another customer does not see the line of this request.
    stage.customer("tono").await;
    let mut tono = stage.agent_of("tono").await;
    let id = one.header("request-id").to_owned();
    let page = tono.get(&format!("/app/build/try?request={id}")).await;
    assert_eq!(page.count("#talk .is-model"), 0);
}

/// The hint names what the ledger will hold for a short question.
#[tokio::test]
async fn the_amount_said_to_be_held_is_enough_for_a_short_question() {
    let (stage, maker, mut agent) = shop().await;
    maker.always(Answer::text("Hello."));
    let hint = agent.get("/app/build/try").await.text("#limit-hint");
    let digits: String = hint.split("Rp").nth(1).unwrap().chars().filter(char::is_ascii_digit).collect();
    let body = r#"{"model":"m-1","limit":"2.000","talk":[{"role":"user","text":"Say hello"}]}"#;
    assert_eq!(talk(&mut agent, &stage, body).await.status, 200);
    let held: i64 = stage.db.one("SELECT max(hold_first) FROM requests").await;
    assert!(Micros::rupiah(digits.parse().unwrap()).get() >= held, "{hint} and the ledger held {held}");
}

/// The line under an answer, what the conversation has cost, and what a question costs.
#[tokio::test]
async fn the_cost_of_a_conversation_is_added_up_from_own_answers_only() {
    let (stage, maker, mut agent) = shop().await;
    maker.always(Answer::text("Hello."));
    let page = agent.get("/app/build/try").await;
    assert!(page.text("h1").starts_with("Ask m-1. A question costs about Rp\u{a0}"), "{}", page.text("h1"));
    let body = r#"{"model":"m-1","limit":"100","talk":[{"role":"user","text":"x"}]}"#;
    let mut ids = Vec::new();
    for _ in 0..2 {
        ids.push(talk(&mut agent, &stage, body).await.header("request-id").to_owned());
    }
    let each: i64 = stage.db.one("SELECT max(cost) FROM requests").await;
    let address = format!("/app/build/try?request={}&before={}", ids[1], ids[0]);
    let page = agent.get(&address).await;
    page.keeps_the_rules();
    let line = page.text(".talk-cost");
    assert!(line.contains("in, ") && line.contains("out, "), "{line}");
    let shown = blance_money::text::rupiah(Micros::new(each * 2)).replace(' ', "\u{a0}");
    assert_eq!(page.text(".try-spent b"), shown);
    stage.customer("tono").await;
    let page = stage.agent_of("tono").await.get(&address).await;
    assert_eq!((page.count(".talk-cost"), page.count(".try-spent")), (0, 0));
}

/// A number that nobody typed is never worked with, and no cap is offered that does not cover the month.
#[tokio::test]
async fn the_estimator_never_reads_another_number_than_was_typed() {
    let (_stage, _maker, mut agent) = shop().await;
    for (query, wrong, says) in [
        ("requests=1,5&tokens_in=1&tokens_out=1", "requests", "Enter a whole number."),
        ("requests=1&tokens_in=2.5&tokens_out=1", "tokens_in", "Enter a whole number."),
        ("requests=1&tokens_in=1&tokens_out=1e3", "tokens_out", "Enter a whole number."),
        ("requests=99999999999999999999&tokens_in=1&tokens_out=1", "requests", "Enter a smaller number."),
    ] {
        let page = agent.get(&format!("/app/build/prices?model=m-1&{query}")).await;
        page.keeps_the_rules();
        assert_eq!(page.error(wrong), says, "{query}");
        let typed = query.split('&').find_map(|pair| pair.strip_prefix(&format!("{wrong}="))).unwrap();
        assert_eq!(page.attr(&format!("#{wrong}"), "value").as_deref(), Some(typed));
        assert_eq!(page.count(".estimate-sum .button"), 0);
    }
    let page = agent.get("/app/build/prices?model=m-1&requests=99999999&tokens_in=99999999&tokens_out=9999").await;
    page.keeps_the_rules();
    assert!(page.text(".estimate-sum").starts_with("Too much for one key"), "{}", page.text(".estimate-sum"));
    assert_eq!(page.count(".estimate-sum .button"), 0);
}

/// The size of an answer at the top is the one that the estimator begins with.
#[tokio::test]
async fn the_estimator_begins_with_the_size_that_was_chosen() {
    let (_stage, _maker, mut agent) = shop().await;
    let page = agent.get("/app/build/prices?size=long").await;
    let value = |name: &str| page.attr(&format!("#estimate [name={name}]"), "value").unwrap();
    assert_eq!(
        (value("size"), value("tokens_in"), value("tokens_out")),
        ("long".into(), "40.000".into(), "1.500".into())
    );
    let page = agent.get("/app/build/prices").await;
    assert_eq!(page.attr("#estimate [name=tokens_in]", "value").as_deref(), Some("2.705"));
}

/// PAR-008, PAR-352: the script of Try calls buying what every page calls it, with online payment and without.
#[tokio::test]
async fn par_352_a_question_without_credit_leads_to_buying_by_its_one_name() {
    let Some(browser) = Browser::start().await else { return };
    for (payments, says) in [(true, "Add credit"), (false, "Contact us to buy credit")] {
        let (stage, _maker, _) = shop_of(Plan { payments, ..Plan::default() }).await;
        let page = stage.page(&browser, Look::desktop(), Some("budi")).await;
        page.goto(&format!("{}/app/build/try", stage.url)).await;
        page.wait_for("#try:not([hidden])").await;
        stage.db.sql("UPDATE wallets SET balance = 1000000").await;
        page.fill("#ask", "Write a story").await;
        page.press("Enter").await;
        page.wait_for("#talk .is-model .talk-cost a").await;
        assert_eq!(page.text("#talk .is-model .talk-cost a").await, says);
        assert_eq!(page.attribute("#talk .is-model .talk-cost a", "href").await.as_deref(), Some("/app/money"));
    }
}
