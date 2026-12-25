//! E33: pages without an address of their own. They come only as the answer to a form: what is shown once, a question before
//! something that opens a door, a form that was filled in wrongly, and a payment in each of its states.

use std::time::Duration;

use blance_e2e::{PASSWORD, Person, Stack};
use blance_shapes::LinkClaim;
use blance_testkit::{Browser, Look, Page, authenticator_code};

use crate::browser;
use crate::matrix::{Chooser, Way, check, look_at, nothing_in};

/// Addresses that only take a form. Opened by hand they lead to the page that has it.
pub const LEAD_BACK: &[(&str, &str)] = &[
    ("/device/check", "/device"),
    ("/app/keys/{id}/resume", "/app/keys/{id}"),
    ("/app/keys/{id}/reveal", "/app/keys/{id}"),
];

/// Presses the button of a form, also of one that the browser itself would not let go: whoever sends a form without our page
/// gets the same answer.
async fn press(page: &Page, form: &str, then: &str) {
    page.take_problems().await;
    page.run(&format!("document.querySelector(\"{form}\").noValidate = true; 0")).await;
    page.click(&format!("{form} button:not([type=button])")).await;
    page.wait_for(then).await;
}

struct Walk<'a> {
    page: Page,
    site: &'a str,
    way: Way,
    wrong: Vec<String>,
}

impl Walk<'_> {
    async fn open(&mut self, path: &str) {
        look_at(&self.page, &format!("{}{path}", self.site), 200, self.way, &mut self.wrong).await;
    }

    async fn is(&mut self, name: &str, status: u16) {
        let got = "performance.getEntriesByType('navigation')[0].responseStatus";
        let got = u16::try_from(self.page.run(got).await.as_u64().unwrap()).unwrap();
        check(&self.page, name, (got, status), self.way, &mut self.wrong).await;
    }

    /// Types the password where the page asks for it again.
    async fn prove(&self) {
        if self.page.count("[name=_proof]").await > 0 {
            self.page.fill("[name=_proof]", PASSWORD).await;
        }
    }
}

async fn walk(stack: &Stack, browser: &Browser, person: &Person, way: Way) -> Vec<String> {
    let page = stack.window(browser, Look::desktop(), person).await;
    let mut look = Walk { page, site: &stack.site, way, wrong: Vec::new() };

    // A key: without a name, with one, shown once, and behind the password a quarter of an hour later.
    look.open("/app/keys/new").await;
    look.page.fill("#name", "").await;
    look.page.click("label:has([name=cap][value=own])").await;
    look.page.fill("[name=own]", "a lot").await;
    press(&look.page, ".new-key", "[aria-invalid=true]").await;
    look.is("a key that was filled in wrongly", 422).await;
    look.page.fill("#name", "my-app").await;
    look.page.fill("[name=own]", "25000").await;
    press(&look.page, ".new-key", "#secret-text").await;
    look.is("a new key", 200).await;
    let key = look.page.run("location.pathname").await.as_str().unwrap().to_owned();
    stack.advance(Duration::from_secs(16 * 60)).await;
    look.open(&key).await;
    press(&look.page, &format!("form[action='{key}/reveal']"), "[name=_proof]").await;
    look.is("the question for the password", 422).await;
    look.page.fill("[name=_proof]", "not my password").await;
    press(&look.page, "form:has([name=_proof])", "[aria-invalid=true]").await;
    look.is("a wrong password there", 422).await;
    look.prove().await;
    press(&look.page, "form:has([name=_proof])", "#secret-text").await;
    look.is("a key that is shown again", 200).await;
    press(&look.page, &format!("form[action='{key}/pause']"), &format!("form[action='{key}/resume']")).await;
    look.is("a paused key", 200).await;

    // A token for programs.
    stack.advance(Duration::from_secs(16 * 60)).await;
    look.open("/app/account/tokens").await;
    look.page.fill("[name=name]", "report").await;
    look.prove().await;
    press(&look.page, "form[action='/app/account/tokens']", "#token").await;
    look.is("a new token", 200).await;

    // Telegram: the link, and the question who that is.
    look.open("/app/account/telegram").await;
    look.prove().await;
    press(&look.page, "form[action='/app/account/telegram']", "svg.qr").await;
    look.is("a link for Telegram", 200).await;
    let address = look.page.attribute(".steps a", "href").await.unwrap();
    let code = address.rsplit('=').next().unwrap().to_owned();
    let claim = LinkClaim {
        code,
        telegram_user_id: 9_000 + person.buyer.user.0,
        name: "W".repeat(64),
        username: Some("a_user_name_of_thirty_two_signs_".to_owned()),
        language: "en".to_owned(),
    };
    stack.accounts().claim_telegram(claim).await.unwrap();
    look.open("/app/account/telegram").await;
    assert_eq!(look.page.count("form[action$='/allow']").await, 1);

    // The second factor: its secret, a wrong code, the recovery codes.
    look.open("/app/account/2fa").await;
    look.prove().await;
    press(&look.page, "form[action='/app/account/2fa/start']", "#secret").await;
    look.is("the secret of the second factor", 200).await;
    let secret = look.page.text("#secret").await;
    look.page.fill("[name=code]", "000000").await;
    press(&look.page, "form[action='/app/account/2fa/finish']", "[aria-invalid=true]").await;
    look.is("a wrong code of the second factor", 422).await;
    look.page.fill("[name=code]", &authenticator_code(&secret, stack.now())).await;
    press(&look.page, "form[action='/app/account/2fa/finish']", ".recovery").await;
    look.is("the recovery codes", 200).await;

    // Money: a wrong amount, a code that nobody has made, and a payment in each state.
    look.open("/app/money").await;
    look.page.click("input[name=amount][value=own]").await;
    look.page.fill("[name=own]", "1").await;
    press(&look.page, "form[action='/app/money']", "[aria-invalid=true]").await;
    look.is("an amount that is too small", 422).await;
    look.open("/app/money").await;
    if look.page.count("details:not([open]) [name=code]").await > 0 {
        look.page.click("details:has([name=code]) summary").await;
    }
    look.page.fill("form[action='/app/money/redeem'] [name=code]", "BLC-AAAA-AAAA-AAAA-AAAA").await;
    press(&look.page, "form[action='/app/money/redeem']", "[aria-invalid=true]").await;
    look.is("a code that nobody has made", 422).await;
    let order = stack.db.order(&person.buyer).await;
    for state in ["pending", "failed", "expired", "cancelled", "needs_review", "credited", "reversed"] {
        let credited = if ["credited", "reversed"].contains(&state) { "rupiah" } else { "0" };
        let reason = if state == "needs_review" { "'underpaid'" } else { "NULL" };
        let back = if state == "reversed" { "rupiah" } else { "0" };
        let sql = "UPDATE orders SET state = 'STATE', credited = CREDITED, taken_back = BACK, review_reason = REASON WHERE id = 'ID'";
        let sql = sql.replace("STATE", state).replace("CREDITED", credited).replace("BACK", back);
        stack.db.sql(sql.replace("REASON", reason).replace("ID", order.to_string().as_str())).await;
        look.open(&format!("/app/money/{order}")).await;
        assert_eq!(look.page.attribute("#payment", "data-state").await.as_deref(), Some(state));
    }

    // The end: the account is closed.
    look.open("/app/account/close").await;
    if look.page.count("[name=credit][value=give]").await > 0 {
        look.page.click("label:has([name=credit][value=give])").await;
    }
    press(&look.page, "form[action='/app/account/close']", "h1").await;
    look.page.wait_for_text("h1", "Your account is closed").await;
    look.is("a closed account", 200).await;
    look.wrong
}

#[tokio::test(flavor = "multi_thread")]
async fn e33_every_page_that_only_a_form_brings_keeps_the_rules_in_every_size_and_theme() {
    let stack = Stack::start().await;
    stack.accounts().remember_bot("sample_bot".to_owned()).await.unwrap();
    let browser = browser().await;
    let mut wrong = Vec::new();
    // One after the other, because each moves the clock.
    for (number, way) in Chooser::default().next(false).into_iter().enumerate() {
        let person = stack.customer(&format!("person-{number}")).await;
        wrong.extend(walk(&stack, &browser, &person, way).await);
    }
    nothing_in(&wrong);
}

#[tokio::test]
async fn e33_an_address_that_only_takes_a_form_leads_to_the_page_that_has_it() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let key = stack.db.key(&rina.buyer).await.id.to_string();
    let mut visitor = stack.visitor();
    visitor.sign_in(&rina).await;
    for (from, to) in LEAD_BACK {
        assert!(blance_web::pages().list().iter().any(|(_, path)| path == from), "{from} is gone");
        let got = visitor.get(&from.replace("{id}", &key)).await;
        assert_eq!(got.leads_to(), to.replace("{id}", &key), "{from}");
    }
}
