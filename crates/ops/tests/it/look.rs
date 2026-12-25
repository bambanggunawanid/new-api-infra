//! Every page in a real browser, with the data of the designs: clean, never wider than the screen, usable without script.
//! With `LOOK=<folder>` it also leaves pictures there.

use blance_accounts::Role;
use blance_money::Micros;
use blance_store::jobs;
use blance_store::names::PrivacyKind;
use blance_testkit::{Browser, Look, Sample, TestDb};
use serde_json::json;

use crate::console::{Console, Person, Setup};

/// The account of the designs and something of everything an operator can meet.
pub async fn busy() -> (Console, Sample) {
    let db = TestDb::new();
    let sample = db.sample().await;
    let review = db
        .order_with(&sample.rina, |o| {
            (o.method, o.provider, o.channel, o.rupiah) = ("crypto", "oxapay", None, 60_000);
            (o.state, o.provider_ref) = ("needs_review", Some("184402771".to_owned()));
        })
        .await;
    let late = db
        .order_with(&sample.rina, |o| {
            (o.rupiah, o.state, o.provider_ref) = (100_000, "expired", Some("T2847120001".to_owned()));
        })
        .await;
    db.sql(format!(
        "UPDATE orders SET review_reason = 'underpaid', received = '{{\"rupiah\": 57000, \"share\": \"0.95\"}}',
                           provider_state = 'Underpaid', checked_at = created_at WHERE id = '{review}'"
    ))
    .await;
    db.sql(format!(
        "UPDATE orders SET alert = 'The provider gave this payment back to the customer.', provider_state = 'REFUND'
         WHERE id = '{late}'"
    ))
    .await;
    db.sql(format!(
        "INSERT INTO order_events (order_id, at, from_state, to_state, actor, note)
         SELECT id, created_at, 'pending', 'needs_review', 'payment:oxapay', '95% of the invoice arrived.' FROM orders WHERE id = '{review}'"
    ))
    .await;
    db.sql(format!(
        "INSERT INTO order_payloads (order_id, provider, at, kind, body)
         SELECT id, 'oxapay', created_at, 'status', '{{\"status\": \"Underpaid\", \"amount\": 60000, \"email\": \"r…@example.com\"}}'
         FROM orders WHERE id = '{review}'"
    ))
    .await;
    db.write(|tx| {
        for (name, error, data) in [
            ("backup", None, json!({"bytes": 18_400_000u64})),
            ("drill", None, json!({"seconds": 41})),
            ("disk", None, json!({"total": 100_000_000_000u64, "free": 38_000_000_000u64})),
            ("payments", None, json!({"asked": 3})),
            ("mail", None, json!({})),
            ("ledger_check", None, json!({"entries": 412})),
            ("purge", Some("the disk was busy"), json!({"rows": 1_204})),
        ] {
            jobs::started(tx, name)?;
            jobs::finished(tx, name, error, Some(&data))?;
        }
        Ok(())
    })
    .await;
    for (name, credit) in
        [("toko-hub", 45_000), ("a-very-long-customer-name-of-40-letters", 0), ("hujan-tim", 999_999_999)]
    {
        db.customer_with(name, |new| new.credit = Micros::rupiah(credit)).await;
    }
    let setup = Setup { warnings: vec!["The breach list is switched off".to_owned()], ..Setup::default() };
    let console = Console::on(db, setup).await;
    (console, sample)
}

/// Does a few things, so that the lists of what was done are not empty.
async fn work(ayu: &Person<'_>, sample: &Sample) {
    let customer = format!("/customers/{}", sample.rina.id);
    ayu.act(&format!("{customer}/add"), &[("amount", "25.000"), ("note", "Sorry for the outage on Monday")]).await;
    let kind = PrivacyKind::Export.as_str();
    ayu.act(
        &format!("{customer}/privacy"),
        &[("kind", kind), ("note", "Mail of today, from the address of the account")],
    )
    .await;
    let code = ayu.code();
    let fields = [("name", "Meetup December"), ("count", "3"), ("amount", "50.000"), ("go", "do"), ("code", &code)];
    let once = blance_common::random_base62(22);
    ayu.post("/money/codes/new", &[&fields[..], &[("_once", &once)]].concat()).await;
}

/// Name and address of every page.
fn pages(sample: &Sample, ids: &Ids) -> Vec<(&'static str, String)> {
    let customer = format!("/customers/{}", sample.rina.id);
    let provider = format!("/service/providers/{}", sample.providers[0].id.0);
    let model = format!("/service/models/{}", sample.models[0].slug);
    vec![
        ("today", "/".to_owned()),
        ("money", "/money".to_owned()),
        ("money-review", format!("/money/{}", ids.review)),
        ("money-credited", format!("/money/{}", sample.credited)),
        ("money-take-back", format!("/money/{}/take-back", sample.credited)),
        ("money-unknown", "/money/unknown".to_owned()),
        ("money-codes", "/money/codes".to_owned()),
        ("money-codes-new", "/money/codes/new".to_owned()),
        ("money-margin", "/money/margin".to_owned()),
        ("customers", "/customers".to_owned()),
        ("customer", customer.clone()),
        ("customer-new", "/customers/new".to_owned()),
        ("customer-add", format!("{customer}/add")),
        ("customer-freeze", format!("{customer}/freeze")),
        ("customer-edit", format!("{customer}/edit")),
        ("customer-erase", format!("{customer}/erase")),
        ("providers", "/service/providers".to_owned()),
        ("provider", provider.clone()),
        ("provider-new", "/service/providers/new".to_owned()),
        ("provider-anthropic", "/service/providers/new?preset=anthropic".to_owned()),
        ("provider-edit", format!("{provider}/edit")),
        ("provider-delete", format!("{provider}/delete")),
        ("models", "/service/models".to_owned()),
        ("model", model.clone()),
        ("model-edit", format!("{model}/edit")),
        ("model-price", format!("{model}/price")),
        ("model-price-rupiah", format!("{model}/price?by=rupiah")),
        ("switches", "/service/switches".to_owned()),
        ("switch-new", "/service/switches/new?scope=provider".to_owned()),
        ("settings", "/service/settings".to_owned()),
        ("setting", "/service/settings/pay.packs_idr".to_owned()),
        ("health", "/service/health".to_owned()),
        ("log", "/log?days=7".to_owned()),
        ("log-request", format!("/log/{}", ids.request)),
        ("log-credit", "/log/credit".to_owned()),
        ("log-audit", "/log/audit?check=yes".to_owned()),
        ("log-privacy", "/log/privacy".to_owned()),
        ("operators", "/operators".to_owned()),
        ("me", "/me".to_owned()),
        ("find", "/find?q=rina".to_owned()),
        ("missing", "/nothing".to_owned()),
    ]
}

struct Ids {
    review: String,
    request: String,
}

#[tokio::test]
async fn every_page_is_right_with_real_data() {
    let (console, sample) = busy().await;
    let ayu = console.owner().await;
    let customer = format!("/customers/{}", sample.rina.id);
    ayu.act(&format!("{customer}/add"), &[("amount", "25.000"), ("note", "Sorry for the outage")]).await;
    let ids = ids(&console).await;
    for (_, path) in pages(&sample, &ids) {
        let answer = ayu.get(&path).await;
        assert!(matches!(answer.status, 200 | 404), "{path} {}: {}", answer.status, answer.words("main"));
        answer.is_right(&path);
    }
}

async fn ids(console: &Console) -> Ids {
    Ids {
        review: console.db.one("SELECT id FROM orders WHERE state = 'needs_review' LIMIT 1").await,
        request: console.db.one("SELECT public_id FROM requests WHERE state = 'ok' ORDER BY id DESC LIMIT 1").await,
    }
}

#[tokio::test]
async fn pages_are_clean_in_a_browser_on_wide_and_narrow_screens() {
    let Some(browser) = Browser::start().await else { return };
    let (console, sample) = busy().await;
    let ayu = console.owner().await;
    console.person("budi", Role::Staff).await;
    work(&ayu, &sample).await;
    let ids = ids(&console).await;
    let pictures = std::env::var_os("LOOK").map(std::path::PathBuf::from);
    let only = std::env::var("ONLY").unwrap_or_default();
    let looks = [
        ("1360", Look::desktop()),
        ("390", Look::phone()),
        ("1360-dark", Look::desktop().dark()),
        ("390-dark", Look::phone().dark()),
    ];
    for (name, look) in looks {
        // Without pictures the dark ones show nothing that the light ones do not.
        if pictures.is_none() && name.ends_with("dark") {
            continue;
        }
        let look = look.less_motion();
        let page = browser.page(look.clone()).await;
        page.goto(&format!("{}/login", console.url)).await;

        sign_in(&page, &ayu).await;
        for (slug, path) in pages(&sample, &ids) {
            if !only.is_empty() && !only.split(',').any(|o| o == slug) {
                continue;
            }
            // A picture of a whole page changes the size of the window, so it is set again for each.
            page.look(&look).await;
            let status = page.goto(&format!("{}{path}", console.url)).await;
            assert!(matches!(status, 200 | 404), "{path} {status}");
            if status == 200 {
                page.assert_clean().await;
            } else {
                page.take_problems().await;
            }
            assert!(!page.scrolls_sideways().await, "{path} is wider than {name}");
            // A phone shows a page that is too wide smaller instead of letting it scroll.
            let seen = page.run("innerWidth").await.as_u64().unwrap();
            assert!(seen <= u64::from(look.width), "{path} needs {seen} pixels on {name}");
            if let Some(folder) = &pictures {
                std::fs::create_dir_all(folder).unwrap();
                std::fs::write(folder.join(format!("{slug}-{name}.png")), page.screenshot_whole().await).unwrap();
            }
        }
        page.close().await;
    }
}

/// Signs in through the pages, as a person does.
pub async fn sign_in(page: &blance_testkit::Page, who: &Person<'_>) {
    page.goto(&format!("{}/login", who.console.url)).await;
    page.fill("#name", &who.name).await;
    page.fill("#password", crate::console::PASSWORD).await;
    page.click("main button.button").await;
    page.wait_for("#code").await;
    page.fill("#code", &who.code()).await;
    page.press("Enter").await;
    page.wait_for(".service-line").await;
}

/// Keeps a picture when somebody wants to look.
async fn picture(page: &blance_testkit::Page, name: &str) {
    let Some(folder) = std::env::var_os("LOOK") else { return };
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(std::path::Path::new(&folder).join(format!("{name}.png")), page.screenshot_whole().await).unwrap();
}

/// Everything here works without the script: the invitation, the second factor, a form, its review, the way back, the code.
#[tokio::test]
async fn an_operator_works_with_the_script_switched_off() {
    let Some(browser) = Browser::start().await else { return };
    let (console, sample) = busy().await;
    let invitation = blance_accounts::operators::By::host("root");
    let invitation = console.accounts.invite_operator(invitation, "ayu".to_owned(), Role::Owner).await.unwrap();
    let look = Look::desktop().without_script().less_motion();
    let page = browser.page(look.clone()).await;
    page.goto(invitation.link.expose()).await;
    page.assert_clean().await;
    picture(&page, "step-invite").await;
    page.look(&look).await;
    page.fill("#password", crate::console::PASSWORD).await;
    page.press("Enter").await;
    page.wait_for("svg.qr").await;
    page.assert_clean().await;
    picture(&page, "step-set-up").await;
    page.look(&look).await;
    let secret = page.text("#secret").await;
    page.fill("#code", &blance_testkit::authenticator_code(&secret, console.db.store.now())).await;
    page.press("Enter").await;
    page.wait_for("#codes").await;
    picture(&page, "step-recovery-codes").await;
    page.look(&look).await;

    let path = format!("{}/customers/{}/add", console.url, sample.rina.id);
    page.goto(&path).await;
    page.fill("#amount", "1500000").await;
    page.press("Enter").await;
    // The browser itself does not send a form without the note.
    page.fill("#note", "Two weeks without service").await;
    page.click("main button.button").await;
    page.wait_for("#code").await;
    page.assert_clean().await;
    picture(&page, "step-review").await;
    page.look(&look).await;
    page.fill("#code", "000000").await;
    page.press("Enter").await;
    page.wait_for("#code-error").await;
    picture(&page, "step-wrong-code").await;
    page.look(&look).await;
    let code = blance_testkit::authenticator_code(&secret, console.db.later(std::time::Duration::from_secs(30)));
    page.fill("#code", &code).await;
    page.press("Enter").await;
    page.wait_for_text(".flash", "added to rina").await;
    picture(&page, "step-done").await;

    page.look(&look).await;
    let model = format!("{}/service/models/{}/price?by=rupiah", console.url, sample.models[0].slug);
    page.goto(&model).await;
    page.fill("#input", "4.890").await;
    page.fill("#write_5m", "61.126").await;
    page.click("main button.button").await;
    page.wait_for_text("main", "ten times").await;
    picture(&page, "step-price-review").await;
}

/// 35-security.md 6: whatever a customer, a program or a provider calls itself stays text on every page.
#[tokio::test]
async fn no_name_becomes_part_of_a_page() {
    let (console, sample) = busy().await;
    let ayu = console.owner().await;
    let customer = format!("/customers/{}", sample.rina.id);
    let bad = "</title></p><form action=/logout><img src=x>";
    ayu.act(&format!("{customer}/add"), &[("amount", "5.000"), ("note", bad)]).await;
    ayu.act(&format!("{customer}/privacy"), &[("kind", "export"), ("note", bad)]).await;
    ayu.act("/service/switches/new?scope=signup", &[("scope", "signup"), ("reason", bad), ("public_text", bad)]).await;
    for sql in [
        "UPDATE users SET display_name = '#', remark = '#'",
        "UPDATE api_keys SET name = '#'",
        "UPDATE providers SET remark = '#', state_reason = '#'",
        "UPDATE models SET name = '#', description = '#', maker = '#'",
        "UPDATE orders SET alert = '#', last_error = '#', provider_state = '#', provider_ref = '#' || id",
        "UPDATE order_payloads SET body = '\"#\"'",
        "UPDATE job_runs SET error = '#'",
        "UPDATE requests SET client = '#'",
        "UPDATE operator_sessions SET user_agent = '#'",
        "INSERT INTO security_events (user_id, at, kind, ip, user_agent, detail)
         SELECT id, 1798000000000, 'new_sign_in', '#', '#', '{}' FROM users",
    ] {
        console.db.sql(sql.replace('#', bad)).await;
    }
    let ids = ids(&console).await;
    let mut seen = 0;
    for (_, path) in pages(&sample, &ids) {
        let page = ayu.get(&path).await;
        assert!(matches!(page.status, 200 | 404), "{path} {}", page.status);
        assert!(!page.html.contains("<form action=/logout") && !page.html.contains("<img src=x"), "{path}");
        seen += usize::from(page.html.contains("&lt;form action"));
    }
    assert!(seen > 8, "the name stood on {seen} pages");
}
