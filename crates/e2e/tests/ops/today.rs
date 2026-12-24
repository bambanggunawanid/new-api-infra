//! E32: whatever goes wrong stands on Today by itself, and leaves it when it is repaired. Everything here goes wrong as it
//! would in service: providers answer badly, mails are refused, the machine says nothing, somebody presses a button.

use std::time::Duration;

use blance_e2e::{Desk, PATIENCE, Plan, Slot, Stack, messages};
use blance_testkit::pay::{Operation, PayState};
use blance_testkit::{Answer, ApiError, Fault, SmtpStage, SmtpTrouble, eventually};
use serde_json::json;

const MINUTE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(3_600);

/// The tasks of Today, as words.
async fn tasks(desk: &mut Desk<'_>) -> String {
    if desk.visitor.get("/").await.status != 200 {
        desk.sign_in().await;
    }
    desk.page("/").await.text(".tasks")
}

/// Waits until a task stands there, or no longer does. Between two looks a little time passes, because jobs do the work.
async fn waits(stack: &Stack, desk: &mut Desk<'_>, words: &str, is_there: bool) {
    let begin = std::time::Instant::now();
    loop {
        let now = tasks(desk).await;
        if now.contains(words) == is_there {
            return;
        }
        let word = if is_there { "is missing" } else { "is still there" };
        assert!(begin.elapsed() < PATIENCE, "{words:?} {word}: {now}");
        stack.advance(Duration::from_secs(5)).await;
    }
}

/// `blancectl` writes down what it has done on the machine.
async fn record(stack: &Stack, args: &[&str]) {
    stack.command(Slot::Blue, &[&["record"], args].concat()).await.good();
}

async fn calm() -> Stack {
    calm_with(Plan::default()).await
}

async fn calm_with(plan: Plan) -> Stack {
    let stack = plan.start().await;
    for (what, data) in
        [("backup", "{\"bytes\": 1000}"), ("drill", "{\"seconds\": 4}"), ("disk", "{\"total\": 100, \"free\": 60}")]
    {
        record(&stack, &[what, "--data", data]).await;
    }
    stack
}

#[tokio::test]
async fn e32_what_goes_wrong_with_providers_and_models_comes_and_goes() {
    let stack = calm().await;
    let mut ayu = stack.desk("ayu").await;
    let model = &stack.outside.model;
    let (provider, sold) = stack.model.clone().unwrap();
    let (provider, sold) = (format!("/service/providers/{}", provider.id.0), format!("/service/models/{}", sold.slug));
    let rina = stack.customer("rina").await;
    let caller = stack.caller(&stack.db.key(&rina.buyer).await);

    // The provider refuses our key. It is off after the first request, and back when the key counts again.
    model.set_keys(&["another"]);
    assert_eq!(caller.ask("/v1/messages", &messages("halo")).await.status, 503);
    waits(&stack, &mut ayu, "Maker is off: HTTP 401", true).await;
    model.set_keys(&[model.key()]);
    waits(&stack, &mut ayu, "Maker is off", false).await;

    // It answers with errors.
    model.always(Answer::error(ApiError::overloaded()));
    for _ in 0..12 {
        caller.ask("/v1/messages", &messages("halo")).await;
    }
    waits(&stack, &mut ayu, "Maker is failing", true).await;
    model.reset();
    stack.advance(20 * MINUTE).await;
    waits(&stack, &mut ayu, "Maker is failing", false).await;

    // Somebody switches it off, and nobody else has the model.
    ayu.act(&format!("{provider}/off"), &[("note", "their service is down")]).await;
    waits(&stack, &mut ayu, "Maker is switched off", true).await;
    ayu.act(&format!("{provider}/on"), &[]).await;
    waits(&stack, &mut ayu, "Maker is switched off", false).await;
    ayu.act(&format!("{sold}/state"), &[("state", "off")]).await;
    waits(&stack, &mut ayu, "No model is on sale", true).await;
    ayu.act(&format!("{sold}/state"), &[("state", "on")]).await;
    waits(&stack, &mut ayu, "No model is on sale", false).await;

    // A price below the cost, a model that ends, a limit for a month.
    let price = |amount| [("input", amount), ("output", amount)];
    ayu.act(&format!("{sold}/price?by=rupiah"), &price("400.000")).await;
    waits(&stack, &mut ayu, "small-1 costs more than it brings", true).await;
    ayu.act(&format!("{sold}/price?by=rupiah"), &price("1.000.000")).await;
    waits(&stack, &mut ayu, "costs more than it brings", false).await;
    let soon = stack.now().plus(10 * 24 * HOUR).to_string();
    ayu.act(&format!("{sold}/edit"), &[("retires_at", &format!("{}T00:00", &soon[..10]))]).await;
    waits(&stack, &mut ayu, "small-1 is switched off by its maker soon", true).await;
    ayu.act(&format!("{sold}/edit"), &[("retires_at", "")]).await;
    waits(&stack, &mut ayu, "is switched off by its maker soon", false).await;
    ayu.act(&format!("{provider}/edit"), &[("month_idr", "10")]).await;
    model.next(Answer::text("Halo dunia, apa kabar hari ini"));
    assert_eq!(caller.ask("/v1/messages", &messages("halo")).await.status, 200);
    waits(&stack, &mut ayu, "of this month’s limit at Maker is spent", true).await;
    ayu.act(&format!("{provider}/edit"), &[("month_idr", "")]).await;
    waits(&stack, &mut ayu, "of this month’s limit", false).await;

    // Without the maker's word nobody is served.
    ayu.act(&format!("{provider}/approval"), &[("approval", ""), ("note", "the contract has ended")]).await;
    waits(&stack, &mut ayu, "Maker may not be sold on yet", true).await;
    ayu.act(&format!("{provider}/approval"), &[("approval", "contract 8"), ("note", "a new one")]).await;
    waits(&stack, &mut ayu, "may not be sold on yet", false).await;
}

#[tokio::test]
async fn e32_what_goes_wrong_with_the_house_comes_and_goes() {
    let stack = calm().await;
    let mut ayu = stack.desk("ayu").await;
    stack.advance(27 * HOUR).await;
    ayu.sign_in().await;
    waits(&stack, &mut ayu, "The last backup is older than a day", true).await;
    record(&stack, &["backup", "--data", "{}", "--error", "no space left"]).await;
    waits(&stack, &mut ayu, "The backup failed: no space left", true).await;
    record(&stack, &["backup", "--data", "{\"bytes\": 1000}"]).await;
    waits(&stack, &mut ayu, "backup failed", false).await;
    record(&stack, &["disk", "--data", "{\"total\": 100, \"free\": 12}"]).await;
    waits(&stack, &mut ayu, "The disk is 88% full", true).await;
    record(&stack, &["disk", "--data", "{\"total\": 100, \"free\": 70}"]).await;
    waits(&stack, &mut ayu, "The disk is", false).await;

    // The paper with the master key.
    waits(&stack, &mut ayu, "The paper copy of the master key was never compared", true).await;
    let fingerprint = {
        let said = stack.command(Slot::Blue, &["keys", "status"]).await.good();
        said.split("fingerprint ").nth(1).unwrap()[..8].to_owned()
    };
    ayu.act("/service/health/confirm-copy", &[("fingerprint", &fingerprint)]).await;
    waits(&stack, &mut ayu, "The paper copy", false).await;

    // Mails are refused, and then taken again.
    stack.outside.mail.always(SmtpStage::Recipient, SmtpTrouble::Refuse(451, "try again later".to_owned()));
    let mut visitor = stack.visitor();
    visitor.ask_for_an_account("nobody-yet", "nobody-yet@example.com", blance_e2e::PASSWORD).await;
    waits(&stack, &mut ayu, "Mails do not go out", true).await;
    stack.outside.mail.heal();
    // The next try of a mail is hours away by now; the test mail goes at once.
    ayu.page("/me").await;
    let body = format!("_csrf={}", ayu.visitor.token());
    ayu.visitor.post("/service/settings/test-mail", &body).await;
    waits(&stack, &mut ayu, "Mails do not go out", false).await;

    // Nobody fetches what the operators should hear: there is no bot, and no address for them.
    ayu.act("/service/switches/new?scope=signup", &[("reason", "a test")]).await;
    stack.advance(11 * MINUTE).await;
    waits(&stack, &mut ayu, "Nobody fetches the messages for Telegram", true).await;
    assert!(!tasks(&mut ayu).await.contains("Mails do not go out"), "that is another fault");
    let bot = stack.bot(false);
    waits(&stack, &mut ayu, "Nobody fetches the messages for Telegram", false).await;
    assert!(bot.stop().await);

    // The settings that the law asks for, a wish about personal data, a stop.
    ayu.act("/service/settings/operator.company", &[("value", "")]).await;
    waits(&stack, &mut ayu, "Nobody can sign up yet", true).await;
    ayu.act("/service/settings/operator.company", &[("value", "PT Contoh")]).await;
    waits(&stack, &mut ayu, "Nobody can sign up yet", false).await;
    let budi = stack.customer("budi").await;
    ayu.act(&format!("/customers/{}/privacy", budi.buyer.id), &[("kind", "erase"), ("note", "a letter")]).await;
    waits(&stack, &mut ayu, "budi asks for their data to be erased", true).await;
    let row = stack.db.one::<i64>("SELECT id FROM privacy_requests").await;
    ayu.act(&format!("/log/privacy/{row}"), &[("state", "done"), ("answer", "Your data is gone.")]).await;
    waits(&stack, &mut ayu, "budi asks", false).await;
    ayu.act("/service/switches/new?scope=all", &[("reason", "a test")]).await;
    waits(&stack, &mut ayu, "You stopped all model requests", true).await;
    ayu.act("/service/switches/lift?scope=all&target=", &[("note", "the test is over")]).await;
    waits(&stack, &mut ayu, "stopped all model requests", false).await;
    let page = ayu.page("/").await;
    assert!(page.text(".numbers").contains("0 internal") || !page.text(".numbers").contains("internal account"));
    ayu.act(&format!("/customers/{}/internal", budi.buyer.id), &[("note", "our own")]).await;
    assert!(ayu.page("/").await.text(".numbers").contains("1 internal account"));
}

#[tokio::test]
async fn e32_what_goes_wrong_with_money_comes_and_goes() {
    let stack = calm().await;
    let mut ayu = stack.desk("ayu").await;
    let budi = stack.customer_with_credit("budi", 0).await;
    let webhook = format!("{}/api/pay/webhook/tripay", stack.site);

    // Money for an order that nobody has made.
    stack.outside.tripay.add("TU-20261223-ABCDEF", 80_000, PayState::Paid);
    stack.outside.tripay.callback("TU-20261223-ABCDEF").to(&webhook).send().await;
    waits(&stack, &mut ayu, "A payment came in for an order we do not know", true).await;
    let href = ayu.page("/money/unknown").await.attr("a[href^='/money/unknown/settle']", "href").unwrap();
    ayu.act(&href, &[("note", "another shop")]).await;
    waits(&stack, &mut ayu, "an order we do not know", false).await;

    // Less crypto than asked for.
    let mut visitor = stack.visitor();
    visitor.headers.push(("x-test-country", "SG".to_owned()));
    visitor.sign_in(&budi).await;
    stack.db.sql("UPDATE users SET country = 'SG'").await;
    visitor.get("/app/money").await;
    let sent =
        visitor.send("/app/money", &[("amount", "100000"), ("method", "CRYPTO"), ("crypto_notice", "yes")]).await;
    let order = sent.leads_to().rsplit('/').next().unwrap().to_owned();
    stack.outside.oxapay.receives(&order, 9_000);
    stack.outside.oxapay.pay(&order);
    stack.outside.oxapay.callback(&order).send().await;
    waits(&stack, &mut ayu, "arrived for a Rp 100.000 order", true).await;
    ayu.page(&format!("/money/{order}")).await;
    ayu.act_at(&format!("/money/{order}/decide"), &[("decision", "arrived"), ("note", "the fee")]).await;
    waits(&stack, &mut ayu, "arrived for a", false).await;

    // The provider takes money back.
    let clears = "The provider gave this payment back";
    stack.db.sql(format!("UPDATE orders SET alert = '{clears} to the customer.' WHERE id = '{order}'")).await;
    waits(&stack, &mut ayu, clears, true).await;
    ayu.act(&format!("/money/{order}/clear-alert"), &[("note", "settled with them")]).await;
    waits(&stack, &mut ayu, clears, false).await;

    // More than the hold: we pay the rest. The level is set by an owner.
    ayu.act("/service/settings/alert.absorbed_idr_day", &[("value", "1")]).await;
    let rina = stack.customer("rina").await;
    let caller = stack.caller(&stack.db.key(&rina.buyer).await);
    stack.settled().await;
    stack.outside.model.next(Answer::text("Halo").usage(blance_money::Usage {
        input: 60_000,
        output: 5,
        ..Default::default()
    }));
    assert_eq!(caller.ask("/v1/messages", &messages("halo")).await.status, 200);
    eventually(PATIENCE, || async { stack.db.one::<i64>("SELECT max(absorbed) FROM requests").await > 0 }).await;
    waits(&stack, &mut ayu, "More cost than usual could not be charged today", true).await;
    ayu.act("/service/settings/alert.absorbed_idr_day", &[("value", "1.000.000")]).await;
    waits(&stack, &mut ayu, "could not be charged today", false).await;

    // The nightly check finds a sum that is wrong.
    let wallet = format!("WHERE user_id = {}", budi.buyer.user.0);
    stack.db.sql(format!("UPDATE wallets SET balance = balance + 1 {wallet}")).await;
    let begin = std::time::Instant::now();
    while !tasks(&mut ayu).await.contains("The nightly check of the ledger failed") {
        assert!(begin.elapsed() < PATIENCE, "{}", tasks(&mut ayu).await);
        stack.advance(20 * MINUTE).await;
    }
    stack.db.sql(format!("UPDATE wallets SET balance = balance - 1 {wallet}")).await;
    let begin = std::time::Instant::now();
    while tasks(&mut ayu).await.contains("The nightly check of the ledger failed") {
        assert!(begin.elapsed() < PATIENCE, "{}", tasks(&mut ayu).await);
        stack.advance(20 * MINUTE).await;
    }
    assert_eq!(json!(stack.db.one::<i64>("SELECT count(*) FROM orders WHERE state = 'needs_review'").await), json!(0));
}

/// What only the settings file knows: it is written anew and the server starts again, as on the machine.
#[tokio::test]
async fn e32_what_the_settings_file_says_comes_and_goes() {
    let settings = vec![("MAIL_FORM", "a slip of the pen".to_owned())];
    let stack = calm_with(Plan { mail: false, settings, ..Plan::default() }).await;
    let mut ayu = stack.desk("ayu").await;
    let words = [
        "Tripay runs in sandbox mode",
        "OxaPay runs in sandbox mode",
        "MAIL_FORM is not a setting",
        "Mail is switched off, so nobody can sign up",
    ];
    for word in words {
        waits(&stack, &mut ayu, word, true).await;
    }
    let file = stack.folder().join("core.env");
    let lines = std::fs::read_to_string(&file).unwrap();
    // Production needs https, which this machine has not, so the providers go altogether.
    let away = ["MAIL_FORM", "PAY_", "TRIPAY_", "CRYPTO_", "OXAPAY_"];
    let kept = lines.lines().filter(|line| !away.iter().any(|name| line.starts_with(name)));
    let mut lines: String = kept.map(|line| format!("{line}\n")).collect();
    let mail = &stack.outside.mail;
    for (name, value) in [
        ("MAIL_MODE", "smtp"),
        ("MAIL_FROM", "Shop <no-reply@example.com>"),
        ("SMTP_HOST", mail.host()),
        ("SMTP_PORT", &mail.port().to_string()),
    ] {
        lines += &format!("{name}='{value}'\n");
    }
    std::fs::write(file, lines).unwrap();
    assert!(stack.stop(Slot::Blue).await.success());
    stack.start_again(Slot::Blue).await;
    for word in words {
        waits(&stack, &mut ayu, word, false).await;
    }
    // Nothing else hides behind them: what is left is what nobody has repaired.
    let left = tasks(&mut ayu).await;
    for word in ["no check against robots", "The paper copy", "No payment provider is connected"] {
        assert!(left.contains(word), "{word}: {left}");
    }
}

#[tokio::test]
async fn e32_silent_payments_an_old_drill_and_a_model_without_a_way_come_and_go() {
    let stack = calm().await;
    let mut ayu = stack.desk("ayu").await;
    record(&stack, &["drill", "--data", "{}", "--error", "the key does not fit"]).await;
    waits(&stack, &mut ayu, "The newest backup did not open", true).await;
    record(&stack, &["drill", "--data", "{\"seconds\": 4}"]).await;
    waits(&stack, &mut ayu, "did not open", false).await;
    stack.advance(9 * 24 * HOUR).await;
    ayu.sign_in().await;
    waits(&stack, &mut ayu, "No backup was tried out for more than 8 days", true).await;
    record(&stack, &["drill", "--data", "{\"seconds\": 4}"]).await;
    waits(&stack, &mut ayu, "tried out for more than 8 days", false).await;

    // The only way of a model is gone. The console refuses to take it away, so somebody was at the file.
    let (_, sold) = stack.model.clone().unwrap();
    let way = "SELECT id FROM routes ORDER BY id LIMIT 1";
    let route = stack.db.one::<i64>(way).await;
    stack.db.sql(format!("UPDATE routes SET enabled = 0 WHERE id = {route}")).await;
    waits(&stack, &mut ayu, &format!("Nobody can answer for {}", sold.slug), true).await;
    ayu.act(&format!("/service/models/{}/routes/{route}", sold.slug), &[("enabled", "yes")]).await;
    waits(&stack, &mut ayu, "Nobody can answer for", false).await;

    // Somebody waits for a payment, and the provider answers nothing that can be read.
    let budi = stack.customer("budi").await;
    let mut visitor = stack.visitor();
    visitor.sign_in(&budi).await;
    visitor.get("/app/money").await;
    visitor.send("/app/money", &[("amount", "100000"), ("method", "QRIS")]).await.leads_to();
    for operation in [Operation::Read, Operation::List] {
        stack.outside.tripay.always(operation, Fault::Status(502, "bad gateway".to_owned()));
    }
    stack.advance(11 * MINUTE).await;
    waits(&stack, &mut ayu, "Payment providers are not asked any more", true).await;
    stack.outside.tripay.heal();
    waits(&stack, &mut ayu, "Payment providers are not asked any more", false).await;
}
