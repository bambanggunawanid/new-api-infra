//! The runbook as somebody follows it: an empty server becomes one that sells, with the pages and the commands that
//! `docs/RUNBOOK.md` names. The documentation for customers is asked the same way.
#![allow(clippy::unwrap_used, clippy::expect_used, reason = "a test ends with the reason")]

mod walk;
mod words;

use std::time::Duration;

use blance_e2e::{Got, OPERATOR_PASSWORD, PASSWORD, Plan, Slot, Stack, Visitor};
use blance_testkit::{Answer, MockModel, authenticator_code, eventually};
use serde_json::json;

/// The owner at the console, with the authenticator app in hand.
struct Owner<'a> {
    stack: &'a Stack,
    at: Visitor,
    secret: String,
}

impl<'a> Owner<'a> {
    /// Section 1: `operator invite`, the link, a password, the second factor, the recovery codes.
    async fn comes_in(stack: &'a Stack, name: &str) -> Self {
        let said = stack.command(Slot::Blue, &["operator", "invite", name]).await.good();
        let link =
            said.lines().find(|line| line.starts_with("http")).expect("the address of the invitation").to_owned();
        let mut at = stack.ops_visitor();
        let got = at.get(&link).await;
        at.follow(got).await;
        let got = at.send("/invite", &[("password", OPERATOR_PASSWORD)]).await;
        let secret = at.follow(got).await.text("#secret");
        let code = authenticator_code(&secret, stack.now());
        let codes = at.send("/setup-2fa", &[("code", &code)]).await;
        assert!(codes.status < 400, "{}", codes.words());
        Self { stack, at, secret }
    }

    async fn page(&mut self, path: &str) -> Got {
        let got = self.at.get(path).await;
        let got = self.at.follow(got).await;
        assert_eq!(got.status, 200, "{path}: {}", got.words());
        got
    }

    /// The form, the review with its code where one is asked, the change. Gives the page that comes then.
    async fn act(&mut self, path: &str, fields: &[(&str, &str)]) -> Got {
        self.page(path).await;
        let to = path.split('?').next().unwrap();
        let first = self.at.send(to, &[fields, &[("go", "review")]].concat()).await;
        let last = if first.status == 303 {
            first
        } else {
            // A code counts once: the next one comes after half a minute.
            self.stack.advance(Duration::from_secs(31)).await;
            let code = authenticator_code(&self.secret, self.stack.now());
            self.at.send(to, &[fields, &[("go", "do"), ("code", code.as_str())]].concat()).await
        };
        // Something that is shown once has no address of its own.
        if last.status == 200 && last.words().contains("shown only now") {
            return last;
        }
        assert_eq!(last.status, 303, "{path}: {}", last.words());
        let next = last.leads_to().to_owned();
        self.page(&next).await
    }
}

/// Section 1 and 2 of the runbook, from the first page to the first request that a stranger has paid for.
#[tokio::test]
async fn e29_an_empty_server_sells_after_the_steps_of_the_runbook() {
    let plan = Plan { is_ready_for_customers: false, ..Plan::default() };
    let stack = plan.start().await;
    let mut dian = Owner::comes_in(&stack, "dian").await;
    let today = dian.page("/").await.words();
    for part in ["No provider is there", "Nobody can sign up yet", "There was never a backup"] {
        assert!(today.contains(part), "{part} in {today}");
    }
    for (key, value) in [
        ("operator.company", "PT Contoh"),
        ("operator.address", "Jalan Contoh 1, Jakarta"),
        ("operator.registration", "NIB 1234567890"),
        ("operator.privacy_contact", "privacy@example.com"),
        ("brand.support_email", "help@example.com"),
    ] {
        dian.act(&format!("/service/settings/{key}"), &[("value", value), ("note", "First set-up")]).await;
    }
    dian.page("/service/settings").await;
    dian.page("/service/providers/new").await;
    let maker = &stack.outside.model;
    let got = dian
        .act(
            "/service/providers/new?preset=custom",
            &[
                ("name", "Maker"),
                ("wire", "anthropic"),
                ("base_url", &maker.url()),
                ("countries", "ID SG"),
                ("policy_date", "2026-11-12"),
                ("label", "main"),
                ("key", maker.key()),
            ],
        )
        .await;
    let provider = got.path.clone();
    dian.act(&format!("{provider}/offers"), &[("models", MODEL)]).await;
    let price = [("rate", "18.000"), ("markup", "25")];
    dian.act(&format!("/service/models/{MODEL}/price?by=dollars"), &price).await;
    dian.act(&format!("/service/models/{MODEL}/state"), &[("state", "on")]).await;
    dian.act(&format!("{provider}/on"), &[]).await;
    dian.page(&provider).await;
    let tested = dian.at.send(&format!("{provider}/test"), &[]).await;
    let tested = dian.at.follow(tested).await.words();
    assert!(tested.contains("answered for"), "{tested}");

    // The owner's own account: made by hand, a link for its password, internal, credit, a key.
    let made = dian
        .act("/customers/new", &[("username", "house"), ("email", "house@example.com"), ("note", "Our own account")])
        .await;
    let words = made.words();
    let link = words.split(' ').find(|word| word.contains("/reset?t=")).expect("the link").to_owned();
    let mut house = stack.visitor();
    let got = house.get(&link).await;
    house.follow(got).await;
    house.send("/reset", &[("password", PASSWORD)]).await.leads_to();
    let asks = sign_in(&mut house, "house").await;
    assert_eq!(asks.path, "/app/email", "{}", asks.words());
    let got = house.send("/app/email", &[]).await;
    let got = house.follow(got).await;
    let code = stack.outside.mail.wait_for("house@example.com", 1).await.code(6).unwrap();
    let to = got.attr("form:has([name=code])", "action").expect("the form for the code");
    let got = house.send(&to, &[("code", &code)]).await;
    house.follow(got).await;
    let answers = [("country", "ID"), ("account_kind", "person"), ("restricted_owner", "no"), ("terms", "yes")];
    let got = house.send("/app/email/answers", &answers).await;
    assert_eq!(got.status, 303, "{}", got.words());
    let page = format!("/customers/{}", stack.db.one::<String>("SELECT public_id FROM users").await);
    dian.act(&format!("{page}/internal"), &[("note", "Our own account")]).await;
    dian.act(&format!("{page}/add"), &[("amount", "20.000"), ("public_text", "To try it"), ("note", "To try it")])
        .await;
    let key = make_key(&mut house, "verify", "10000").await;
    stack.outside.model.next(Answer::text("Halo"));
    assert_eq!(ask(&stack, &key).await, 200, "an internal account does not wait for the approval");

    // A customer from outside pays, and waits for the approval. How they sign up: E01.
    let rina = stack.customer_with_credit("rina", 0).await;
    let mut at = stack.visitor();
    at.sign_in(&rina).await;
    at.get("/app/money").await;
    let path = at.send("/app/money", &[("amount", "50000"), ("method", "QRIS")]).await.leads_to().to_owned();
    let order = path.rsplit('/').next().unwrap().to_owned();
    stack.outside.tripay.pay(&order);
    stack.outside.tripay.callback(&order).send().await;
    assert_eq!(at.get(&path).await.attr("#payment", "data-state").as_deref(), Some("credited"));
    let key = make_key(&mut at, "my-app", "25000").await;
    assert_eq!(ask(&stack, &key).await, 503, "without an approval");
    dian.act(&format!("{provider}/approval"), &[("approval", "Contract 12, 1 Dec 2026"), ("note", "Signed")]).await;
    stack.outside.model.next(Answer::text("Halo"));
    eventually(Duration::from_secs(5), || async { ask(&stack, &key).await == 200 }).await;

    let today = dian.page("/").await.words();
    for part in ["No provider is there", "Nobody can sign up yet", "Record the approval"] {
        assert!(!today.contains(part), "{part} in {today}");
    }
    // A new address: it needs a key of its own, and the old key is never sent there.
    let second = MockModel::builder().keys(&["sk-of-the-new-address-0001"]).start().await;
    let there = second.url();
    let to = format!("{provider}/move");
    dian.page(&to).await;
    dian.at.send(&to, &[("base_url", &there), ("go", "review")]).await;
    stack.advance(Duration::from_secs(31)).await;
    let code = authenticator_code(&dian.secret, stack.now());
    let without = [("base_url", there.as_str()), ("go", "do"), ("code", &code), ("label", "main"), ("key", "")];
    let got = dian.at.send(&to, &without).await;
    assert_eq!(got.status, 422, "a new address without a key: {}", got.words());
    let urls = "SELECT base_url FROM providers";
    assert_eq!(stack.db.one::<String>(urls).await, maker.url(), "nothing was moved");
    dian.act(&to, &[("base_url", &there), ("label", "main"), ("key", second.key())]).await;
    assert_eq!(stack.db.one::<String>(urls).await, there);
    assert_eq!(stack.db.one::<i64>("SELECT count(*) FROM provider_keys").await, 1, "the old key is wiped");
    dian.act(&format!("{provider}/edit"), &[("countries", "ID SG"), ("policy_date", "2026-12-01")]).await;
    dian.act(&format!("{provider}/on"), &[]).await;
    dian.act(&format!("{provider}/approval"), &[("approval", "Contract 13"), ("note", "Signed")]).await;
    let paid_at_the_first = maker.paid_calls();
    second.always(Answer::text("Halo"));
    eventually(Duration::from_secs(5), || async { ask(&stack, &key).await == 200 }).await;
    assert_eq!((maker.paid_calls(), second.refused()), (paid_at_the_first, Vec::<String>::new()));
    stack.db.is_sound().await;
}

async fn sign_in(who: &mut Visitor, name: &str) -> Got {
    who.get("/login").await;
    let got = who.send("/login", &[("login", name), ("password", PASSWORD)]).await;
    who.follow(got).await
}

/// The form for a new key. Gives the key that its page shows.
async fn make_key(who: &mut Visitor, name: &str, cap: &str) -> String {
    who.get("/app/keys/new").await;
    let made = who.send("/app/keys/new", &[("name", name), ("cap", "own"), ("own", cap)]).await;
    let page = made.leads_to().split('?').next().unwrap().to_owned();
    who.get(&page).await.text("#secret-text")
}

/// The status of one small question.
async fn ask(stack: &Stack, key: &str) -> u16 {
    let question = json!([{"role": "user", "content": "Halo"}]);
    let body = json!({"model": MODEL, "max_tokens": 100, "messages": question});
    let client = reqwest::Client::builder().tls_certs_only([]).no_proxy().build().unwrap();
    let request = client.post(format!("{}/v1/messages", stack.api)).header("x-api-key", key).json(&body);
    request.send().await.unwrap().status().as_u16()
}

/// A model of which the console knows limits and price.
const MODEL: &str = "claude-haiku-5-5";
