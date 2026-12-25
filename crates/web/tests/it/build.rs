//! Build: connecting a program, trying a model, prices.

use std::time::Duration;

use blance_money::Micros;
use blance_shapes::Code;
use blance_testkit::{Answer, ApiError, Browser, Buyer, Look, MockModel, NewRefusals, TestKey, TestModel, eventually};

use crate::stage::{PASSWORD, Plan, Stage};

const RP: fn(i64) -> Micros = Micros::rupiah;

struct Shop {
    stage: Stage,
    maker: MockModel,
    budi: Buyer,
    key: TestKey,
    model: TestModel,
}

/// A customer with credit, a key, and a model that answers.
async fn shop() -> Shop {
    let stage = Stage::open().await;
    let maker = MockModel::start().await;
    let provider = stage.db.provider("Maker One", &maker.url(), maker.key()).await;
    let model = stage.db.model("m-1", provider).await;
    let budi = stage.customer("budi").await;
    stage.db.credit(budi.user, RP(500_000)).await;
    let key = stage.db.key_with(&budi, |key| (key.name, key.cap) = ("my-app".into(), RP(50_000))).await;
    Shop { stage, maker, budi, key, model }
}

#[tokio::test]
async fn par_103_connect_shows_the_two_lines_to_change_for_the_chosen_key_model_and_language() {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    let page = agent.get("/app/build").await;
    page.keeps_the_rules();
    assert_eq!(page.text("h1"), "Connect your code.");
    // The one that was never used comes first; those that are stopped are named, not offered.
    assert_eq!(page.text(".pick [aria-current] b"), "analytics-worker");
    assert!(page.words().contains("so they are not listed."), "{}", page.words());
    assert_eq!(page.count("#sample .code-new"), 2);
    let code = page.text("#sample");
    assert!(code.contains("https://api.example.com/v1") && code.contains("claude-haiku-5-5"), "{code}");
    assert!(page.text("#first-call h2").starts_with("Waiting for the first request from analytics-worker"));
    for (lang, has) in
        [("node", "new OpenAI({"), ("curl", "/v1/chat/completions"), ("anthropic", "from anthropic import")]
    {
        let page = agent.get(&format!("/app/build?lang={lang}&model=claude-opus-5-6")).await;
        page.keeps_the_rules();
        let code = page.text("#sample");
        assert!(code.contains(has) && code.contains("claude-opus-5-6"), "{code}");
    }
    // A key that is stopped can be looked at, and the page says why nothing comes.
    let batch = stage.sample.as_ref().unwrap().mobile.id;
    let page = agent.get(&format!("/app/build?key={batch}")).await;
    page.keeps_the_rules();
    assert_eq!(page.text("#first-call h2"), "mobile-app-test takes no requests now.");
    assert_eq!(agent.get("/app/build?key=x&model=y&lang=z").await.status, 200);
}

#[tokio::test]
async fn before_there_is_a_key_or_a_model_connect_says_what_comes_first() {
    let stage = Stage::open().await;
    stage.customer("budi").await;
    let mut agent = stage.agent_of("budi").await;
    let page = agent.get("/app/build").await;
    page.keeps_the_rules();
    assert_eq!(page.attr("#first-call .button", "href").as_deref(), Some("/app/keys/new"));
    assert!(page.words().contains("No models are enabled for your account yet."), "PAR-097");
    let page = agent.get("/app/build/prices").await;
    page.keeps_the_rules();
    assert!(page.words().contains("No models are enabled for your account yet."));
    let page = agent.get("/app/build/try").await;
    page.keeps_the_rules();
    assert_eq!(page.count("form.try-form"), 0);
}

#[tokio::test]
async fn a_key_made_a_moment_ago_stands_whole_in_the_code() {
    let Shop { stage, maker: _maker, .. } = shop().await;
    let agent = stage.agent_of("budi").await;
    let network = blance_common::Network::local();
    let visit = stage.accounts.visit(&agent.cookie_header(), &network).await.unwrap().unwrap();
    let new = serde_json::json!({ "name": "fresh", "cap_idr_micro": RP(10_000) });
    let new = serde_json::from_value(new).unwrap();
    let made = stage.accounts.create_key(&visit, new, None).await.unwrap();
    let mut agent = agent;
    let page = agent.get("/app/build").await;
    assert!(
        page.text("#sample").contains(made.secret.expose()) && page.words().contains("The key of fresh is complete.")
    );
}

/// 35-security.md 6: an older sign-in is confirmed first, in the same form.
#[tokio::test]
async fn a_key_is_revealed_in_the_code_after_the_password_and_for_ten_minutes() {
    let (stage, _maker, mut agent) = crate::trying::shop().await;
    stage.customer("tono").await;
    stage.db.later(Duration::from_secs(16 * 60));
    let page = agent.get("/app/build").await;
    page.keeps_the_rules();
    assert!(page.text("#sample").contains("api_key=\"YOUR_KEY\""), "{}", page.text("#sample"));
    assert!(
        !page.body.contains('…') || !page.text("#env").contains('…'),
        "a shortened key would be copied and refused"
    );
    let form = agent.form("/app/build/reveal", &[("lang", "node")]);
    let got = agent.send("/app/build/reveal", &[("lang", "node")]).await;
    got.keeps_the_rules();
    assert_eq!((got.status, got.count("#_proof")), (422, 1));
    assert_eq!(agent.send("/app/build/reveal", &[("_proof", "wrong wrong wrong")]).await.status, 422);
    let got = agent.send("/app/build/reveal", &[("_proof", PASSWORD)]).await;
    assert!(got.leads_to().starts_with("/app/build?key=key_") && got.leads_to().contains("lang=node"));
    let here = got.leads_to().to_owned();
    assert!(agent.follow(got).await.text("#sample").contains("apiKey: \"sk-blc-"));
    assert_eq!(stage.db.one::<i64>("SELECT count(*) FROM security_events WHERE kind = 'key_revealed'").await, 1);
    // Another browser of the same customer asks for itself, and somebody else finds no such key.
    let mut other = stage.agent_of("budi").await;
    assert!(other.get(&here).await.text("#sample").contains("YOUR_KEY"));
    let mut tono = stage.agent_of("tono").await;
    let own = tono.get("/app/account").await.attr("form[action='/logout'] [name=_csrf]", "value").unwrap();
    let form = form.split('&').filter(|pair| !pair.starts_with("_csrf=")).collect::<Vec<_>>().join("&");
    assert_eq!(tono.post("/app/build/reveal", &format!("{form}&_csrf={own}")).await.status, 404);
    stage.db.later(Duration::from_secs(601));
    assert!(agent.get(&here).await.text("#sample").contains("YOUR_KEY"));
}

/// An empty balance is named before the code is run, not after its refusal.
#[tokio::test]
async fn without_credit_connect_says_that_the_next_request_would_be_refused() {
    let (stage, _maker, mut agent) = crate::trying::shop().await;
    assert!(agent.get("/app/build").await.text("#first-call").starts_with("Waiting for the first request"));
    stage.db.sql("UPDATE wallets SET balance = 0").await;
    let page = agent.get("/app/build").await;
    page.keeps_the_rules();
    assert!(page.text("#first-call").starts_with("Your credit is used up."), "{}", page.text("#first-call"));
    assert_eq!(page.attr("#first-call .button", "href").as_deref(), Some("/app/money"));
    assert!(page.text(".pick").contains("left of its cap"));
}

#[tokio::test]
async fn many_keys_are_a_menu() {
    let Shop { stage, budi, .. } = &shop().await;
    for n in 0..9 {
        stage.db.key_with(budi, |key| key.name = format!("k-{n}")).await;
    }
    let mut agent = stage.agent_of("budi").await;
    let page = agent.get("/app/build").await;
    page.keeps_the_rules();
    assert_eq!((page.count(".pick li"), page.count("#key option")), (5, 10));
}

/// The first call: running, then what it cost; a refusal with its repair.
#[tokio::test]
async fn the_page_follows_the_first_request_of_the_key() {
    let Shop { stage, budi, key, model, .. } = &shop().await;
    let mut agent = stage.agent_of("budi").await;
    stage.db.hold(key, model, 40).await;
    let page = agent.get("/app/build").await;
    page.keeps_the_rules();
    assert_eq!(page.text("#first-call h2"), "A request from my-app is running.");
    assert!(page.attr("#first-call", "data-follow").unwrap().contains(&key.id.to_string()));
    stage.db.later(Duration::from_secs(1));
    let other = stage.db.key_with(budi, |key| key.name = "second".into()).await;
    stage.db.request(&other, model, 30).await;
    let page = agent.get(&format!("/app/build?key={}", other.id)).await;
    page.keeps_the_rules();
    assert!(page.text("#first-call h2").starts_with("It worked: Rp\u{a0}"), "{}", page.text("#first-call"));
    // An hour later it says nothing about what is connected now.
    stage.db.later(Duration::from_secs(3_600));
    let mut agent = stage.agent_of("budi").await;
    let page = agent.get(&format!("/app/build?key={}", other.id)).await;
    assert_eq!(page.text("#first-call h2"), "Waiting for a request from second…");
    let refused = NewRefusals {
        key: Some(other.row),
        code: Code::ModelNotAllowed,
        model: "m-1".into(),
        at: vec![stage.db.store.now()],
        tokens: None,
        limit: None,
        needed: None,
        left: None,
    };
    stage.db.refusals(budi.user, refused).await;
    let page = agent.get(&format!("/app/build?key={}", other.id)).await;
    page.keeps_the_rules();
    let words = page.text("#first-call");
    assert!(words.contains("this key may not use that model") && words.contains("Change its models"), "{words}");
}

/// PAR-095, PAR-096
#[tokio::test]
async fn par_095_prices_say_what_credit_buys_and_what_a_month_costs() {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    let page = agent.get("/app/build/prices").await;
    page.keeps_the_rules();
    assert_eq!(page.text("h1"), "Rp\u{a0}100.000 buys about\u{a0}660\u{a0}answers of claude-haiku-5-5.");
    assert_eq!(page.count(".prices tbody tr"), 6);
    let sonnet = page.text("#claude-sonnet-5-6");
    for text in ["Rp\u{a0}48.900", "Rp\u{a0}4.890", "Rp\u{a0}97.800 for 1 hour", "Rp\u{a0}244.500", "Copy the ID"] {
        assert!(sonnet.contains(text), "{text} in {sonnet}");
    }
    let page = agent.get("/app/build/prices?model=claude-sonnet-5-6").await;
    assert_eq!(page.text(".estimate-big b"), "Rp\u{a0}1.359.909");
    let button = page.attr(".estimate-sum .button", "href").unwrap();
    assert!(button.contains("cap=1400000") && button.contains("period=month"), "{button}");
    let page = agent.get("/app/build/prices?q=deep&size=long").await;
    page.keeps_the_rules();
    assert!(page.words().contains("1 of 6 models."));
    assert!(page.attr(".segments a", "href").unwrap().contains("q=deep"));
    let page = agent.get("/app/build/prices?q=nobody").await;
    page.keeps_the_rules();
    assert_eq!(page.text("h1"), "No model matches “nobody”.");
    let page = agent.get("/app/build/prices?model=gpt-5-mini&requests=1.000&tokens_in=x&tokens_out=5").await;
    page.keeps_the_rules();
    assert_eq!(page.error("tokens_in"), "Enter a whole number.");
    assert_eq!(page.count(".estimate-big"), 0);
    let page = agent.get("/app/build/prices?requests=0").await;
    assert_eq!(page.count(".estimate-sum .button"), 0, "a cap of nothing is no cap");
}

/// PAR-098 to PAR-102: a conversation in a browser, its cost, stopping, an error, clearing.
#[tokio::test]
async fn par_098_try_streams_an_answer_and_says_what_it_cost() {
    let Some(browser) = Browser::start().await else { return };
    let Shop { stage, maker, .. } = shop().await;
    let page = stage.page(&browser, Look::desktop(), Some("budi")).await;
    page.goto(&format!("{}/app/build/try", stage.url)).await;
    page.wait_for("#try").await;
    assert!(page.text("#payer").await.contains("Paid by a key of its own"));
    stage.picture(&page, "try-first").await;
    page.look(&Look::desktop()).await;

    maker.next(Answer::text("Halo, **Budi**.\n\n```\nlet a = 1;\n```\nSelamat <b>pagi</b>."));
    page.wait_for("#try").await;
    page.fill("#ask", "Say hello").await;
    page.press("Enter").await;
    page.wait_for_text("#talk .is-model .talk-cost", "See the request").await;
    let text = page.text("#talk .is-model .talk-text").await;
    assert!(text.contains("Selamat <b>pagi</b>.") && !text.contains("```"), "{text}");
    assert_eq!(page.count("#talk pre").await, 1);
    let cost = page.text("#talk .is-model .talk-cost").await;
    assert!(cost.starts_with("Rp") && cost.contains("tokens in"), "{cost}");
    page.wait_for_text("#payer", "Paid by the key Playground").await;
    assert_eq!(
        stage
            .db
            .one::<i64>(
                "SELECT count(*) FROM requests r JOIN api_keys k ON k.id = r.key_id WHERE k.kind = 'playground'"
            )
            .await,
        1
    );
    stage.picture(&page, "try-answer").await;
    page.look(&Look::desktop()).await;
    page.assert_clean().await;
}

#[tokio::test]
async fn par_101_an_answer_can_be_stopped_sent_again_and_cleared() {
    let Some(browser) = Browser::start().await else { return };
    let Shop { stage, maker, .. } = shop().await;
    let page = stage.page(&browser, Look::desktop(), Some("budi")).await;
    page.goto(&format!("{}/app/build/try", stage.url)).await;
    page.wait_for("#try").await;
    // Stopped before anything came: the message is back in its field.
    maker.always(Answer::hang());
    page.fill("#ask", "First").await;
    page.press("Enter").await;
    page.wait_for_text("#send", "Stop").await;
    page.click("#send").await;
    page.wait_until_gone("#talk .is-model").await;
    assert_eq!(page.run("document.getElementById('ask').value").await, "First");
    // Refused by the maker: a sentence of ours, and once more.
    maker.always(Answer::error(ApiError::new(500, "api_error", "secret words of the maker")));
    page.press("Enter").await;
    page.wait_for("[data-again]").await;
    assert!(!page.text("#talk").await.contains("secret words"), "PAR-357");
    page.take_problems().await;
    maker.always(Answer::text("There it is."));
    page.click("[data-again]").await;
    page.wait_for_text("#talk .is-model .talk-cost", "See the request").await;
    assert_eq!((page.count(".is-you").await, page.count(".is-model").await), (1, 1));
    page.click("#clear").await;
    page.wait_for("#try-empty").await;
    assert_eq!(page.count("#talk .is-you").await, 0);
    page.assert_clean().await;
}

#[tokio::test]
async fn the_stream_takes_only_our_own_script() {
    let Shop { stage, maker: _maker, .. } = shop().await;
    let mut agent = stage.agent_of("budi").await;
    let page = agent.get("/app/build/try").await;
    page.keeps_the_rules();
    let token = page.attr("#try input[name=_csrf]", "value").unwrap();
    let body = r#"{"model":"m-1","limit":"100","talk":[{"role":"user","text":"Say hello"}]}"#;
    let json = ("content-type", "application/json".to_owned());
    let own = ("origin", stage.url.clone());
    let site = ("sec-fetch-site", "same-origin".to_owned());
    let path = "/app/build/try/stream";
    let post = axum::http::Method::POST;
    let without = agent.ask(post.clone(), path, &[json.clone(), own.clone(), site.clone()], Some(body)).await;
    assert_eq!(without.status, 403);
    let good = agent.ask(post, path, &[json, own, site, ("x-csrf-token", token)], Some(body)).await;
    assert_eq!(good.status, 200, "{}", good.body);
    assert!(good.header("content-type").starts_with("text/event-stream"));
    assert!(good.body.contains("event: blance_receipt"), "{}", good.body);
    let id = good.header("request-id").to_owned();
    eventually(Duration::from_secs(5), || async {
        let mut agent = agent.clone();
        agent.get(&format!("/app/build/try?request={id}")).await.text(".talk-cost b").starts_with("Rp")
    })
    .await;
}

#[tokio::test]
async fn build_fits_every_size() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Plan { sample: true, ..Plan::default() }.open().await;
    let page = stage.page(&browser, Look::desktop(), Some("rina")).await;
    for (path, name) in [("/app/build", "connect"), ("/app/build/prices", "prices"), ("/app/build/try", "try")] {
        stage.walk(&page, path, 200).await;
        page.goto(&format!("{}{path}", stage.url)).await;
        stage.picture(&page, name).await;
    }
}
