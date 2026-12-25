//! E01 and E02: the way of a customer from the first visit to the first receipt, once in a real browser with scripts and
//! once without any.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test ends with the reason")]

use std::time::Duration;

use blance_client::ask::{Models, Question, Turn};
use blance_client::{Http, Program};
use blance_common::{Origin, Secret};
use blance_e2e::{PASSWORD, Stack};
use blance_money::Micros;
use blance_money::text::{rupiah, rupiah_exact};
use blance_testkit::{Answer, Browser, Gate, Look, Page, eventually};

const SOON: Duration = Duration::from_secs(20);

async fn browser() -> Browser {
    Browser::start().await.expect("these tests need Chromium: set CHROMIUM to its path")
}

/// Opens an address of the website and ends the test unless the page is there and clean.
async fn open(page: &Page, stack: &Stack, path: &str) {
    assert_eq!(page.goto(&format!("{}{path}", stack.site)).await, 200, "{path}");
}

/// Whether an amount stands on the page. Between "Rp" and the number stands a space that never breaks.
async fn says(page: &Page, amount: &str) {
    let plain = |text: &str| text.replace('\u{a0}', " ");
    let words = plain(&page.text("main").await);
    assert!(words.contains(&plain(amount)), "{amount} in {words}");
}

/// Makes an account with the pages for it: name, address, password, and the code from the mail.
async fn sign_up(page: &Page, stack: &Stack, name: &str) {
    open(page, stack, "/signup").await;
    let email = format!("{name}@example.com");
    page.fill("#username", name).await;
    page.fill("#email", &email).await;
    page.fill("#password", PASSWORD).await;
    page.click("label:has([value=person])").await;
    page.click("label:has([name=terms])").await;
    page.click(".form button.is-wide").await;
    page.wait_for_url("/signup/verify").await;
    let code = stack.outside.mail.wait_for(&email, 1).await.code(6).expect("a code of 6 digits in the mail");
    // While the mail is on its way the page loads itself again.
    page.wait_for_text(".lead", "We sent a 6-digit code").await;
    page.fill("#code", &code).await;
    page.click(".form button.is-wide").await;
    page.wait_for_url("/app").await;
}

#[tokio::test]
async fn e01_somebody_makes_an_account_with_the_code_from_the_mail() {
    let stack = Stack::start().await;
    let browser = browser().await;
    let page = browser.page(Look::desktop()).await;
    sign_up(&page, &stack, "budi").await;
    let (count, verified): (i64, bool) = stack
        .db
        .read(|c| {
            Ok(c.query_row("SELECT count(*), max(email_verified_at) > 0 FROM users", (), |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?)
        })
        .await;
    assert_eq!((count, verified), (1, true));
    // The browser is signed in, and nobody else is.
    open(&page, &stack, "/device").await;
    assert_eq!(stack.visitor().get("/device").await.status, 303);
    page.assert_clean().await;
}

#[tokio::test]
async fn e01_from_the_first_visit_to_the_first_receipt_in_a_browser() {
    let stack = Stack::start().await;
    let browser = browser().await;
    let page = browser.page(Look::desktop()).await;
    sign_up(&page, &stack, "budi").await;

    // Rp 100.000 by QRIS. The page changes by itself when the money has come.
    open(&page, &stack, "/app/money").await;
    page.click("label:has([name=amount][value='100000'])").await;
    page.click("label:has([name=method][value=QRIS])").await;
    page.click("form[action='/app/money'] button:not([type=button])").await;
    page.wait_for_url("/app/money/TU-").await;
    page.wait_for(".pay-picture svg").await;
    let order = page.url().await.rsplit('/').next().unwrap().to_owned();
    stack.outside.tripay.pay(&order);
    assert_eq!(stack.outside.tripay.callback(&order).send().await.status, 200);
    page.wait_for("#payment[data-state=credited]").await;
    assert_eq!(stack.db.one::<i64>("SELECT balance FROM wallets").await, 100_000_000_000);

    let left = first_requests(&page, &stack).await;
    open(&page, &stack, "/app/money").await;
    says(&page, &rupiah(left)).await;
    page.assert_clean().await;
}

#[tokio::test]
async fn e01_a_customer_with_credit_makes_a_key_and_sees_what_each_request_costs() {
    let stack = Stack::start().await;
    let browser = browser().await;
    let rina = stack.customer("rina").await;
    let page = stack.window(&browser, Look::desktop(), &rina).await;
    first_requests(&page, &stack).await;
    page.assert_clean().await;
}

/// From a balance of Rp 100.000 to a key and the receipt of a request. Returns what is left.
async fn first_requests(page: &Page, stack: &Stack) -> Micros {
    // A key with a cap of Rp 50.000. It is shown whole, once.
    open(page, stack, "/app/keys/new").await;
    page.fill("#name", "my-app").await;
    page.click("label:has([name=cap][value='50000'])").await;
    page.click(".new-key button.button").await;
    page.wait_for("#secret-text").await;
    let key = page.text("#secret-text").await;
    assert!(key.starts_with("sk-blc-"));

    // The first requests with our own client. While one runs, Home shows what is held; when it ends, what it really cost.
    let http = Http::builder(Program::Cli, "0.1.0").build().unwrap();
    let origin = |text: &str| Origin::parse(text).unwrap();
    let models = Models::new(&http, &origin(&stack.site), &origin(&stack.api), Secret::new(key));
    let question = Question {
        model: "small-1".to_owned(),
        system: String::new(),
        turns: vec![Turn::user("Halo")],
        longest: 1_000,
    };
    let ask = async || models.ask(&question).await.unwrap_or_else(|lost| panic!("{lost:?}"));
    stack.outside.model.next(Answer::text("Halo"));
    assert_eq!(ask().await.whole().await.unwrap_or_else(|(_, lost)| panic!("{lost:?}")).0, "Halo");
    open(page, stack, "/app").await;
    page.wait_for("#finished li").await;
    let gate = Gate::new();
    stack.outside.model.next(Answer::text("Halo dunia").gate_after(3, &gate));
    let answer = ask().await;
    gate.reached().await;
    let id = stack.db.one::<String>("SELECT public_id FROM requests WHERE state = 'running'").await;
    assert!(stack.db.one::<Micros>("SELECT held FROM wallets").await > Micros::rupiah(1_000));
    page.wait_for(&format!("#running #run-{id}")).await;
    gate.open();
    let text = answer.whole().await.unwrap_or_else(|(_, lost)| panic!("{lost:?}")).0;
    let begin = std::time::Instant::now();
    assert_eq!(text, "Halo dunia");
    page.wait_for(&format!("#finished #req-{id}")).await;
    // Within a second. On a machine that is busy with other things one of a few is enough: a wait that is built in would
    // delay them all.
    let mut fastest = begin.elapsed();
    for _ in 0..5 {
        if fastest < Duration::from_secs(1) {
            break;
        }
        stack.outside.model.next(Answer::text("Halo lagi"));
        let answer = ask().await.whole().await;
        let begin = std::time::Instant::now();
        answer.unwrap_or_else(|(_, lost)| panic!("{lost:?}"));
        let newest = stack.db.one::<String>("SELECT public_id FROM requests ORDER BY id DESC LIMIT 1").await;
        page.wait_for(&format!("#finished #req-{newest}")).await;
        fastest = fastest.min(begin.elapsed());
    }
    assert!(fastest < Duration::from_secs(1), "{fastest:?}");

    // Receipt, statement and balance say the same, to the last micro-rupiah.
    stack.at_rest().await;
    let cost = stack.db.one::<Micros>(format!("SELECT cost FROM requests WHERE public_id = '{id}'")).await;
    let all = stack.db.one::<Micros>("SELECT sum(cost) FROM requests").await;
    let left = stack.db.one::<Micros>("SELECT balance FROM wallets").await;
    assert_eq!(all + left, Micros::rupiah(100_000));
    open(page, stack, &format!("/app/requests/{id}")).await;
    says(page, &rupiah_exact(cost)).await;
    stack.db.is_sound().await;
    left
}

#[tokio::test]
async fn e02_paying_works_without_a_script() {
    let stack = Stack::start().await;
    let rina = stack.customer_with_credit("rina", 0).await;
    let mut visitor = stack.visitor();
    visitor.sign_in(&rina).await;

    // Pay by QRIS.
    visitor.get("/app/money").await;
    let sent = visitor.send("/app/money", &[("amount", "100000"), ("method", "QRIS")]).await;
    let path = sent.leads_to().to_owned();
    let order = path.rsplit('/').next().unwrap().to_owned();
    stack.outside.tripay.pay(&order);
    stack.outside.tripay.callback(&order).send().await;
    assert_eq!(visitor.get(&path).await.attr("#payment", "data-state").as_deref(), Some("credited"));

    // A code for Rp 25.000 more, made by the operators.
    let code = stack.top_up_code(25_000).await;
    visitor.get("/app/money").await;
    let sent = visitor.send("/app/money/redeem", &[("code", &code)]).await;
    assert_eq!(visitor.follow(sent).await.status, 200);
    assert_eq!(stack.db.one::<Micros>("SELECT balance FROM wallets").await, Micros::rupiah(125_000));
    stack.db.is_sound().await;
}

#[tokio::test]
async fn e02_keys_and_requests_work_without_a_script() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let mut visitor = stack.visitor();
    visitor.sign_in(&rina).await;

    // A key, and a request that is on its page.
    visitor.get("/app/keys/new").await;
    let made = visitor.send("/app/keys/new", &[("name", "my-app"), ("cap", "25000")]).await;
    let key_page = made.leads_to().split('?').next().unwrap().to_owned();
    let secret = visitor.get(&key_page).await.text("#secret-text");
    stack.outside.model.next(Answer::text("Halo dunia"));
    let ask = async || {
        let body = serde_json::json!({"model": "small-1", "max_tokens": 100, "messages": [{"role": "user", "content": "Halo"}]});
        let client = reqwest::Client::builder().tls_certs_only([]).no_proxy().build().unwrap();
        let request = client.post(format!("{}/v1/messages", stack.api)).bearer_auth(&secret).json(&body);
        request.send().await.unwrap().status().as_u16()
    };
    assert_eq!(ask().await, 200);
    let id = stack.db.one::<String>("SELECT public_id FROM requests").await;
    assert_eq!(visitor.get(&format!("/app/requests/{id}")).await.status, 200);

    // Raise the cap, pause, resume, show the key again.
    visitor.get(&format!("{key_page}/raise")).await;
    let raised = visitor.send(&format!("{key_page}/raise"), &[("cap", "own"), ("own", "60000")]).await;
    assert_eq!(visitor.follow(raised).await.status, 200);
    assert_eq!(stack.db.one::<Micros>("SELECT cap FROM api_keys WHERE kind = 'normal'").await, Micros::rupiah(60_000));
    // The switch on the page of the key.
    visitor.get(&key_page).await;
    visitor.send(&format!("{key_page}/pause"), &[]).await.leads_to();
    assert_eq!(ask().await, 403);
    visitor.get(&key_page).await;
    visitor.send(&format!("{key_page}/resume"), &[]).await.leads_to();
    stack.outside.model.next(Answer::text("Halo lagi"));
    assert_eq!(ask().await, 200);
    // Ten minutes later the key is hidden, and after a quarter of an hour the password is asked for.
    stack.advance(Duration::from_secs(16 * 60)).await;
    assert_eq!(visitor.get(&key_page).await.count("#secret-text"), 0);
    let asked = visitor.send(&format!("{key_page}/reveal"), &[]).await;
    assert_eq!((asked.status, asked.count("#secret-text")), (422, 0), "{}", asked.words());
    let shown = visitor.send(&format!("{key_page}/reveal"), &[("_proof", PASSWORD)]).await;
    let shown = visitor.follow(shown).await;
    assert_eq!(shown.text("#secret-text"), secret);

    visitor.send("/logout", &[]).await.leads_to();
    assert_eq!(visitor.get("/app").await.status, 303);
    eventually(SOON, || async { stack.db.one::<i64>("SELECT held FROM wallets").await == 0 }).await;
    stack.db.is_sound().await;
}
