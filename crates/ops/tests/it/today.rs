//! E32: every cause on Today appears when it is true and goes when it is repaired.

use std::time::Duration;

use blance_accounts::config::{MailWay, SmtpServer, SmtpTls};
use blance_store::settings;
use blance_store::{Tx, jobs};
use blance_testkit::TestDb;
use serde_json::json;

use crate::console::{Console, Person, Setup};

const HOUR: Duration = Duration::from_secs(3_600);

async fn heads(who: &Person<'_>) -> String {
    who.page("/").await.words(".tasks")
}

/// Appears after `cause`, and is gone after `repair`.
async fn comes_and_goes(who: &Person<'_>, words: &str, cause: &str, repair: &str) {
    let db = &who.console.db;
    assert!(!heads(who).await.contains(words), "{words} is there before its cause");
    db.sql(cause).await;
    assert!(heads(who).await.contains(words), "{words} is missing: {}", heads(who).await);
    db.sql(repair).await;
    assert!(!heads(who).await.contains(words), "{words} stays after the repair");
}

async fn run(db: &TestDb, name: &'static str, error: Option<&'static str>, data: serde_json::Value) {
    db.write(move |tx: &Tx| {
        jobs::started(tx, name)?;
        jobs::finished(tx, name, error, Some(&data))
    })
    .await;
}

/// A service where nothing is wrong.
async fn calm() -> Console {
    let db = TestDb::new();
    let provider = db.provider("Anthropic", "https://api.example.com", "sk-1").await;
    db.model("sonnet", provider).await;
    for name in ["backup", "drill", "payments", "mail", "ledger_check"] {
        run(&db, name, None, json!({})).await;
    }
    run(&db, "disk", None, json!({"total": 100, "free": 60})).await;
    db.write(|tx| {
        for (key, value) in [
            ("operator.company", "PT Contoh"),
            ("operator.address", "Jalan Merdeka 1"),
            ("operator.registration", "123"),
            ("operator.privacy_contact", "privacy@example.com"),
        ] {
            settings::set(tx, key, &json!(value), "test").unwrap();
        }
        settings::remember(tx, "vault.copy_confirmed", &json!({"at": 1})).unwrap();
        Ok(())
    })
    .await;
    let smtp = SmtpServer { host: "127.0.0.1".to_owned(), port: 1, tls: SmtpTls::Off, login: None };
    let from = blance_accounts::config::From { from: "shop@example.com".parse().unwrap(), reply_to: None };
    let setup = Setup {
        mail: Some(MailWay::Smtp { from, server: smtp }),
        settings: vec![
            ("PAY_PROVIDER", String::new()),
            ("TRIPAY_MODE", String::new()),
            ("CRYPTO_ENABLED", "false".to_owned()),
        ]
        .into_iter()
        .chain(
            [
                "TRIPAY_MERCHANT_CODE",
                "TRIPAY_API_KEY",
                "TRIPAY_PRIVATE_KEY",
                "OXAPAY_MERCHANT_KEY",
                "PAY_TEST_BASE_URLS",
            ]
            .map(|name| (name, String::new())),
        )
        .collect(),
        warnings: Vec::new(),
    };
    Console::on(db, setup).await
}

#[tokio::test]
async fn nothing_needs_anybody_when_nothing_is_wrong() {
    let console = calm().await;
    let ayu = console.owner().await;
    // The invitation of the test itself has told the operators something.
    console.db.sql("DELETE FROM outbox").await;
    let page = ayu.page("/").await;
    let warnings = page.words(".tasks");
    assert!(page.words("main").contains("Nothing needs you."), "{warnings}");
    assert!(page.words(".service-line").contains("Working."));
    assert!(!page.has(".places .count"), "and no number stands beside the navigation");
}

#[tokio::test]
async fn causes_about_providers_and_models_come_and_go() {
    let console = calm().await;
    let ayu = console.owner().await;
    let provider = |set: &str| format!("UPDATE providers SET {set}");
    comes_and_goes(
        &ayu,
        "Anthropic is off: its key was refused",
        &provider("state = 'tripped', state_reason = 'its key was refused', state_at = 0"),
        &provider("state = 'on', state_reason = NULL"),
    )
    .await;
    comes_and_goes(
        &ayu,
        "Anthropic may not be sold on yet",
        &provider("approval_ref = NULL"),
        &provider("approval_ref = 'letter'"),
    )
    .await;
    comes_and_goes(
        &ayu,
        "sonnet costs more than it brings",
        "UPDATE routes SET cost = '{\"input\": 9000000, \"output\": 9000000, \"write_5m\": 9000000, \"write_1h\": 9000000, \"read\": 9000000}'",
        "UPDATE routes SET cost = '{}'",
    )
    .await;
    let soon = console.db.store.now().plus(24 * HOUR).get();
    comes_and_goes(
        &ayu,
        "sonnet is switched off by its maker soon",
        &format!("UPDATE models SET retires_at = {soon}"),
        "UPDATE models SET retires_at = NULL",
    )
    .await;
    let key = {
        let buyer = console.db.customer_with("budi", |new| new.credit = blance_money::Micros::rupiah(500_000)).await;
        console.db.key_with(&buyer, |key| key.cap = blance_money::Micros::rupiah(400_000)).await
    };
    let provider_row = console.count("SELECT id FROM providers").await;
    let model = blance_testkit::TestModel {
        id: blance_common::ModelId(console.count("SELECT id FROM models").await),
        slug: "sonnet".to_owned(),
        price: blance_common::PriceId(console.count("SELECT id FROM prices").await),
        provider: blance_common::ProviderId(provider_row),
    };
    for _ in 0..5 {
        console.db.request(&key, &model, 1_000).await;
    }
    comes_and_goes(
        &ayu,
        "Anthropic is failing",
        "UPDATE requests SET state = 'failed'",
        "UPDATE requests SET state = 'ok'",
    )
    .await;
    // Half of what is charged is our cost: five times Rp 500 of a limit of Rp 3.000.
    comes_and_goes(
        &ayu,
        "of this month’s limit at Anthropic is spent",
        &provider("options = '{\"month_idr\": 3000}'"),
        &provider("options = '{}'"),
    )
    .await;
}

#[tokio::test]
async fn causes_about_the_house_come_and_go() {
    let console = calm().await;
    let ayu = console.owner().await;
    console.db.sql("DELETE FROM outbox").await;
    let job = |name: &str, set: &str| format!("UPDATE job_runs SET {set} WHERE name = '{name}'");
    let now = console.db.store.now().get();
    comes_and_goes(
        &ayu,
        "The last backup is older than a day",
        &job("backup", "ok_at = 0"),
        &job("backup", &format!("ok_at = {now}")),
    )
    .await;
    comes_and_goes(
        &ayu,
        "No backup was tried out",
        &job("drill", "ok_at = 0"),
        &job("drill", &format!("ok_at = {now}")),
    )
    .await;
    comes_and_goes(
        &ayu,
        "The disk is 85% full",
        &job("disk", "data = '{\"total\": 100, \"free\": 15}'"),
        &job("disk", "data = '{\"total\": 100, \"free\": 60}'"),
    )
    .await;
    comes_and_goes(
        &ayu,
        "The nightly check of the ledger failed",
        &job("ledger_check", "error = 'a sum is wrong'"),
        &job("ledger_check", "error = NULL"),
    )
    .await;
    comes_and_goes(&ayu, "Mails do not go out", &job("mail", "error = '554 no'"), &job("mail", "error = NULL")).await;
    // Messages for Telegram are not mails: another program fetches them.
    let waits = |channel: &str| {
        format!(
            "INSERT INTO outbox (public_id, channel, kind, dedupe_key, state, next_at, not_after, created_at)
             VALUES ('out_{channel}', '{channel}', 'switch_set', '{channel}', 'queued', {old}, {now}, {old})",
            old = now - 11 * 60_000
        )
    };
    let gone = "DELETE FROM outbox";
    comes_and_goes(&ayu, "Nobody fetches the messages for Telegram", &waits("telegram_ops"), gone).await;
    console.db.sql(waits("telegram_ops")).await;
    assert!(!heads(&ayu).await.contains("Mails do not go out"));
    console.db.sql(gone).await;
    comes_and_goes(&ayu, "Mails do not go out", &waits("email"), gone).await;
    comes_and_goes(
        &ayu,
        "The paper copy of the master key was never compared",
        "DELETE FROM settings WHERE key = 'vault.copy_confirmed'",
        "INSERT INTO settings (key, value, updated_at, updated_by) VALUES ('vault.copy_confirmed', '{\"at\": 1}', 1, 'test')",
    )
    .await;
    // Settings are read once a second everywhere, so this one is changed the way an operator does it.
    let empty = ayu.act("/service/settings/operator.company", &[("value", "")]).await;
    assert!(empty.contains("saved") && heads(&ayu).await.contains("Nobody can sign up yet"));
    ayu.act("/service/settings/operator.company", &[("value", "PT Contoh")]).await;
    assert!(!heads(&ayu).await.contains("Nobody can sign up yet"));

    let budi = console.db.customer("budi").await;
    let path = format!("/customers/{}", budi.id);
    ayu.act(&format!("{path}/privacy"), &[("kind", "erase"), ("note", "a letter")]).await;
    assert!(heads(&ayu).await.contains("budi asks for their data to be erased"));
    let row = console.count("SELECT id FROM privacy_requests").await;
    ayu.act(&format!("/log/privacy/{row}"), &[("state", "done"), ("answer", "Your data is gone.")]).await;
    assert!(!heads(&ayu).await.contains("budi asks"));

    ayu.act("/service/switches/new?scope=all", &[("scope", "all"), ("reason", "a test")]).await;
    assert!(heads(&ayu).await.contains("You stopped all model requests"));
    assert!(ayu.page("/").await.words(".service-line").contains("stopped by you"));
    ayu.act(
        "/service/switches/lift?scope=all&target=",
        &[("scope", "all"), ("target", ""), ("note", "the test is over")],
    )
    .await;
    assert!(!heads(&ayu).await.contains("stopped"));
}

#[tokio::test]
async fn causes_about_money_come_and_go() {
    let console = calm().await;
    let ayu = console.owner().await;
    let budi = console.db.customer("budi").await;
    let order = console.db.order(&budi).await;
    let set = |set: &str| format!("UPDATE orders SET {set} WHERE id = '{order}'");
    comes_and_goes(
        &ayu,
        "A payment of Rp 50.000 needs a decision",
        &set("state = 'needs_review', review_reason = 'other_coin'"),
        &set("state = 'pending', review_reason = NULL"),
    )
    .await;
    comes_and_goes(&ayu, "Look at this one", &set("alert = 'Look at this one.'"), &set("alert = NULL")).await;
    let stored = "INSERT INTO order_payloads (order_id, provider, at, kind, body)
                  VALUES ('TU-20261220-AAAAAA', 'tripay', 1798000000000, 'unknown', '{\"amount\": 100000, \"money\": 1}')";
    comes_and_goes(
        &ayu,
        "A payment came in for an order we do not know",
        stored,
        "DELETE FROM order_payloads WHERE kind = 'unknown'",
    )
    .await;
    // Silence matters only while somebody waits, and then after ten minutes.
    console.db.later(11 * Duration::from_secs(60));
    assert!(heads(&ayu).await.contains("Payment providers are not asked any more"));
    run(&console.db, "payments", None, json!({})).await;
    assert!(!heads(&ayu).await.contains("Payment providers are not asked any more"));
}

#[tokio::test]
async fn what_only_the_settings_file_knows_stands_there_too() {
    let setup = Setup { warnings: vec!["The breach list is switched off".to_owned()], ..Setup::default() };
    let console = Console::on(TestDb::new(), setup).await;
    let ayu = console.owner().await;
    let page = ayu.page("/").await;
    let heads = page.words(".tasks");
    for words in [
        "Tripay runs in sandbox mode",
        "OxaPay runs in sandbox mode",
        "Mail is switched off",
        "The breach list is switched off",
    ] {
        assert!(heads.contains(words), "{words}: {heads}");
    }
    assert!(page.words(".service-line").contains("No provider is on"));
    console.db.customer_with("internal-one", |new| new.internal = true).await;
    assert!(ayu.page("/").await.words(".numbers").contains("1 internal account"));
}
