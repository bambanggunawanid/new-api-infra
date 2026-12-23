//! `/authorize` and `/device`.

use std::time::Duration;

use blance_accounts::programs::TokenForm;
use blance_common::{Country, Network};

use crate::stage::{Agent, PASSWORD, Stage};

const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";

pub fn authorize(name: &str) -> String {
    format!(
        "/authorize?client_id=blance-cli&redirect_uri=http%3A%2F%2F127.0.0.1%3A49152%2Fcallback&code_challenge={CHALLENGE}\
         &code_challenge_method=S256&state=abc&scope=account%3Aread+keys%3Aread+keys%3Awrite&device_name={name}"
    )
}

/// A program asks for a code from this country, as `blance login --device` does.
pub async fn start(stage: &Stage, country: &str) -> blance_shapes::DeviceStart {
    let network = Network { country: Country::parse(country), ..Network::local() };
    let scopes = "account:read keys:read keys:write";
    stage.accounts.start_code_sign_in("blance-cli", scopes, "build-server-01", &network).await.unwrap()
}

async fn agent(stage: &Stage) -> Agent {
    stage.customer("rina").await;
    stage.agent_of("rina").await
}

/// E36, the browser half.
#[tokio::test]
async fn e36_the_command_line_signs_in_through_the_browser_with_a_cap() {
    let stage = Stage::open().await;
    let mut agent = agent(&stage).await;
    let page = agent.get(&authorize("rina-laptop")).await;
    assert_eq!(page.status, 200);
    assert_eq!(page.text("h1"), "Let the command line sign in?");
    assert!(page.words().contains("rina-laptop") && page.words().contains("never a key itself"));
    assert!(page.header("content-security-policy").contains("form-action 'self' http://127.0.0.1:*"));
    assert_eq!(page.header("referrer-policy"), "same-origin");
    assert_eq!(page.attr("[name=cap][checked]", "value").as_deref(), Some("50000"));
    assert_eq!(page.attr("#period option[selected]", "value").as_deref(), Some("month"));
    let got = agent.send("/authorize", &[("cap", "own"), ("own", ""), ("answer", "allow")]).await;
    assert_eq!((got.status, got.error("own").is_empty()), (422, false), "PAR-342: no program without a cap");
    let got = agent.send("/authorize", &[("own", "75.000"), ("period", "day"), ("answer", "allow")]).await;
    let to = got.leads_to().to_owned();
    assert!(to.starts_with("http://127.0.0.1:49152/callback?code=") && to.ends_with("&state=abc"), "{to}");
    let code = to.split(['=', '&']).nth(1).unwrap().to_owned();
    let form = TokenForm {
        grant_type: "authorization_code".to_owned(),
        client_id: "blance-cli".to_owned(),
        code,
        code_verifier: VERIFIER.to_owned(),
        redirect_uri: "http://127.0.0.1:49152/callback".to_owned(),
        ..TokenForm::default()
    };
    stage.accounts.exchange(form).await.unwrap();
    let cap: i64 = stage.db.one("SELECT cap FROM api_keys WHERE kind = 'device'").await;
    let period: String = stage.db.one("SELECT cap_period FROM api_keys WHERE kind = 'device'").await;
    assert_eq!((cap, period.as_str()), (75_000_000_000, "day"));
}

#[tokio::test]
async fn deny_tells_the_program_and_a_strange_one_is_sent_nowhere() {
    let stage = Stage::open().await;
    let mut agent = agent(&stage).await;
    agent.get(&authorize("a")).await;
    let got = agent.send("/authorize", &[("answer", "deny")]).await;
    assert_eq!(got.leads_to(), "http://127.0.0.1:49152/callback?error=access_denied&state=abc");
    let strange = authorize("a").replace("127.0.0.1", "evil.example");
    let page = agent.get(&strange).await;
    assert_eq!((page.status, page.count("main form")), (400, 0));
    assert!(page.words().contains("Nothing was allowed."));
    let form = agent.clone();
    let mut form = {
        let mut a = form;
        a.get(&authorize("a")).await;
        a
    };
    let got = form.send("/authorize", &[("redirect_uri", "https://evil.example/callback"), ("answer", "deny")]).await;
    assert_eq!(got.status, 400, "a changed form leads nowhere either");
    let page = agent.get(&authorize("a").replace("S256", "plain")).await;
    assert_eq!(page.leads_to(), "http://127.0.0.1:49152/callback?error=invalid_request&state=abc");
}

#[tokio::test]
async fn whoever_has_to_sign_in_first_comes_back_to_the_program() {
    let stage = Stage::open().await;
    stage.customer("rina").await;
    let mut agent = stage.agent();
    let page = agent.open(&authorize("rina-laptop")).await;
    assert_eq!(page.text("h1"), "Sign in");
    let got = agent.send("/login", &[("login", "rina"), ("password", PASSWORD)]).await;
    assert_eq!(agent.follow(got).await.text("h1"), "Let the command line sign in?");
    stage.db.clock.advance(Duration::from_secs(16 * 60));
    agent.get(&authorize("rina-laptop")).await;
    let got = agent.send("/authorize", &[("answer", "allow"), ("cap", "100000")]).await;
    assert_eq!((got.status, got.count("[name=_proof]")), (422, 1), "an older session is asked for the password");
    assert_eq!(got.attr("[name=cap][checked]", "value").as_deref(), Some("100000"), "and the amount stays");
    let got = agent.send("/authorize", &[("answer", "allow"), ("_proof", PASSWORD)]).await;
    assert!(got.leads_to().contains("?code="));
}

/// E36, the code half: what protects against somebody else's code.
#[tokio::test]
async fn e36_a_code_is_typed_by_hand_and_always_asks_for_the_password() {
    let stage = Stage::open().await;
    let mut agent = agent(&stage).await;
    stage.db.clock.advance(Duration::from_secs(1));
    let started = start(&stage, "ID").await;
    let page = agent.get(&format!("/device?code={}", started.user_code)).await;
    assert_eq!(page.attr("#code", "value").as_deref(), Some(""), "a link alone is never enough");
    assert_eq!(page.header("referrer-policy"), "same-origin");
    let got = agent.send("/device/check", &[("code", "BCDF-GHJK")]).await;
    assert_eq!(got.status, 422);
    assert!(got.error("code").starts_with("This code is not right"));
    stage.db.clock.advance(Duration::from_secs(40));
    let page = agent.send("/device/check", &[("code", &started.user_code.to_lowercase())]).await;
    assert_eq!(page.status, 200);
    let words = page.words();
    for part in
        ["Did you just start this yourself?", "It says its name is", "build-server-01", "Indonesia", "40\u{a0}s"]
    {
        assert!(words.contains(part), "{part}: {words}");
    }
    assert_eq!(page.count("[name=_proof]"), 1, "also in a fresh session");
    assert_eq!(page.count("[name=keys_write][checked]"), 0, "more rights are never ticked before");
    assert_eq!(page.count("[name=same_person]"), 0);
    let got = agent.send("/device/done", &[("answer", "allow")]).await;
    assert_eq!((got.status, got.count("[name=_proof]")), (422, 1));
    let got = agent.send("/device/done", &[("answer", "allow"), ("_proof", PASSWORD)]).await;
    assert_eq!(got.leads_to(), "/device/done");
    assert!(agent.follow(got).await.words().contains("Go back to your terminal."));
    let scopes: String = stage.db.one("SELECT scopes FROM device_requests").await;
    assert!(!scopes.contains("keys:write"), "{scopes}");
    assert_eq!(agent.get("/device/check").await.leads_to(), "/device");
}

#[tokio::test]
async fn a_machine_in_another_country_needs_a_tick_and_can_be_refused() {
    let stage = Stage::open().await;
    let mut agent = agent(&stage).await;
    let started = start(&stage, "SG").await;
    agent.get("/device").await;
    let page = agent.send("/device/check", &[("code", &started.user_code)]).await;
    assert!(page.words().contains("The machine is in Singapore. You are in Indonesia."));
    let got = agent.send("/device/done", &[("answer", "allow"), ("_proof", PASSWORD)]).await;
    assert_eq!(got.status, 422);
    assert!(got.error("same_person").contains("Tick this box if the machine is yours."));
    let got = agent.send("/device/done", &[("answer", "deny")]).await;
    assert_eq!(got.leads_to(), "/device/done?denied");
    assert!(agent.follow(got).await.words().contains("Never use a code that somebody sent you."));
    let state: String = stage.db.one("SELECT state FROM device_requests").await;
    assert_eq!(state, "denied");
}

#[tokio::test]
async fn too_many_wrong_codes_have_to_wait() {
    let stage = Stage::open().await;
    let mut agent = agent(&stage).await;
    agent.get("/device").await;
    let mut got = agent.send("/device/check", &[("code", "x")]).await;
    for _ in 0..5 {
        got = agent.send("/device/check", &[("code", "BCDF-GHJK")]).await;
    }
    assert!(got.error("code").starts_with("Too many attempts. Try again in"), "{}", got.error("code"));
}
