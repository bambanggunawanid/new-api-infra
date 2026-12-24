use blance_accounts::Role;
use blance_accounts::config::SmtpTls as Tls;
use blance_accounts::people::MailState;
use blance_shapes::{Notice, Private};
use blance_store::outbox::{self, To};
use blance_testkit::{Gate, SmtpStage, SmtpTls, SmtpTrouble, TestCa};
use serde_json::json;

use super::*;

/// Queues a code for an address.
async fn queue(shop: &Shop, email: &'static str, dedupe: &'static str) {
    let notice = Notice::SignupCode { code: Private("123456".to_owned()), minutes: 15 };
    shop.db.write(move |tx| outbox::push(tx, To::Address { user: None, email }, &notice, dedupe)).await;
}

async fn row(shop: &Shop) -> (String, i64, Option<String>, bool) {
    shop.db
        .read(|c| {
            let sql = "SELECT state, tries, reply, facts_enc IS NULL AND target_enc IS NULL FROM outbox ORDER BY id DESC LIMIT 1";
            Ok(c.query_row(sql, (), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?)
        })
        .await
}

#[tokio::test]
async fn a_mail_has_text_html_and_the_headers_it_needs() {
    let shop = Shop::open_with(|config| {
        let MailWay::Smtp { from, .. } = &mut config.mail else { panic!("SMTP") };
        from.reply_to = Some("help@example.com".parse().unwrap());
    })
    .await;
    queue(&shop, "budi@example.com", "one").await;
    assert_eq!(shop.accounts.send_mail().await.unwrap(), 1);
    let mail = &shop.smtp.mails()[0];
    assert_eq!(
        (mail.from.as_str(), mail.to.as_slice()),
        ("no-reply@example.com", ["budi@example.com".to_owned()].as_slice())
    );
    let header = |name: &str| mail.header(name).unwrap();
    assert_eq!(
        (header("reply-to"), header("auto-submitted")),
        ("help@example.com".to_owned(), "auto-generated".to_owned())
    );
    assert!(header("from").contains("Shop") && header("date").contains("23 Dec 2026 07:00:00"), "{}", header("date"));
    let id: String = shop.db.one("SELECT public_id FROM outbox").await;
    assert_eq!(header("message-id"), format!("<{id}@localhost>"), "a double can be recognised");
    assert!(mail.text().contains("123456") && mail.html().contains("123456") && mail.text().contains(SITE));
    assert_eq!(row(&shop).await, ("sent".to_owned(), 1, None, true), "the contents are gone once it is sent");
    assert_eq!(shop.accounts.send_mail().await.unwrap(), 0);
}

#[tokio::test]
async fn a_mail_waits_and_is_tried_again_until_it_is_too_old() {
    let shop = Shop::open().await;
    shop.smtp.always(SmtpStage::Connect, SmtpTrouble::BreakOff);
    queue(&shop, "budi@example.com", "one").await;
    let mut tried = Vec::new();
    for second in 0..3_700u64 {
        if shop.accounts.send_mail().await.unwrap() > 0 {
            tried.push(second);
        }
        // Nothing is due most of the time: jump there.
        let next: i64 = shop
            .db
            .one("SELECT coalesce(min(next_at), 0) FROM outbox WHERE state = 'queued' AND channel = 'email'")
            .await;
        if next == 0 {
            break;
        }
        shop.db.clock.set(blance_common::Ms::new(next.max(shop.db.store.now().get())));
    }
    assert_eq!(tried.len(), 4, "at once, after 30 s, 2 min and 10 min; the next one would be too late for a code");
    let sql = "SELECT count(*) FROM outbox WHERE channel = 'email' AND state = 'expired' AND facts_enc IS NULL";
    assert_eq!(shop.db.one::<i64>(sql).await, 1, "and the code is wiped");
}

#[tokio::test]
async fn an_address_that_does_not_exist_is_given_up_and_our_own_faults_are_not() {
    let shop = Shop::open().await;
    shop.smtp.trouble(SmtpStage::Recipient, SmtpTrouble::Refuse(550, "5.1.1 <budi@example.com> unknown".to_owned()));
    queue(&shop, "budi@example.com", "one").await;
    shop.accounts.send_mail().await.unwrap();
    let (state, _, reply, wiped) = row(&shop).await;
    assert_eq!((state.as_str(), wiped), ("failed", true));
    assert!(reply.as_ref().unwrap().contains("550") && !reply.unwrap().contains("budi@"));

    let login = Shop::open_with(|config| {
        let MailWay::Smtp { server, .. } = &mut config.mail else { panic!("SMTP") };
        server.login = Some(("mailer@example.test".to_owned(), secret("wrong")));
    })
    .await;
    queue(&login, "budi@example.com", "one").await;
    login.accounts.send_mail().await.unwrap();
    assert_eq!(row(&login).await.0, "queued", "a refused login says nothing about the address");
}

#[tokio::test]
async fn failing_mail_is_seen_by_every_server_and_told_once() {
    let shop = Shop::open_with(|config| config.ops_email = Some("ops@example.com".parse().unwrap())).await;
    let other = shop.second();
    assert_eq!(shop.accounts.mail_state().await.unwrap(), MailState::Working);
    shop.smtp.always(SmtpStage::Connect, SmtpTrouble::Refuse(554, "no service for you".to_owned()));
    for (address, dedupe) in
        [("a@example.com", "1"), ("b@example.com", "2"), ("c@example.com", "3"), ("d@example.com", "4")]
    {
        queue(&shop, address, dedupe).await;
    }
    shop.accounts.send_mail().await.unwrap();
    for accounts in [&shop.accounts, &other] {
        assert!(matches!(accounts.mail_state().await.unwrap(), MailState::Failing(why) if why.contains("554")));
    }
    assert_eq!(shop.db.one::<i64>("SELECT count(*) FROM outbox WHERE kind = 'mail_failing'").await, 1);
    // After ten minutes without a try the pages open again: somebody has to find out whether it works.
    shop.db.clock.advance(minutes(10));
    assert_eq!(other.mail_state().await.unwrap(), MailState::Working);
}

#[tokio::test]
async fn operators_get_mail_when_no_bot_tells_them() {
    let shop = Shop::open_with(|config| {
        config.ops_email = Some("ops@example.com".parse().unwrap());
        config.ops = Origin::parse("https://ops.example.com").unwrap();
    })
    .await;
    let notice = Notice::TestMail { by: "ayu".to_owned() };
    shop.db.write(move |tx| outbox::push(tx, To::Operators, &notice, "test")).await;
    shop.accounts.send_mail().await.unwrap();
    assert_eq!(shop.smtp.mails_to("ops@example.com")[0].subject(), "Test mail from BlanceAI");

    let with_bot = Shop::open().await;
    let notice = Notice::TestMail { by: "ayu".to_owned() };
    with_bot.db.write(move |tx| outbox::push(tx, To::Operators, &notice, "test")).await;
    assert_eq!(with_bot.accounts.send_mail().await.unwrap(), 0, "the bot fetches it");
}

#[tokio::test]
async fn a_customer_reads_mails_in_the_own_language_and_time() {
    let shop = Shop::open().await;
    let budi = shop.db.customer_with("budi", |new| new.zone = "Asia/Jayapura".to_owned()).await;
    shop.db.sql("UPDATE users SET language = 'id'").await;
    shop.db
        .write(move |tx| outbox::push(tx, To::Customer(budi.user), &Notice::PasswordChanged { at: tx.now() }, "x"))
        .await;
    shop.accounts.send_mail().await.unwrap();
    let text = shop.smtp.mails()[0].text();
    assert!(text.contains("23 Des 2026") && text.contains("16:00 WIT"), "{text}");
}

#[tokio::test]
async fn two_servers_send_a_mail_once() {
    let shop = Shop::open().await;
    let gate = Gate::new();
    shop.smtp.trouble(SmtpStage::Content, SmtpTrouble::Hold(gate.clone()));
    queue(&shop, "budi@example.com", "one").await;
    queue(&shop, "budi@example.com", "one").await;
    let other = shop.second();
    let first = tokio::spawn({
        let accounts = shop.accounts.clone();
        async move { accounts.send_mail().await.unwrap() }
    });
    gate.reached().await;
    assert_eq!(other.send_mail().await.unwrap(), 0);
    gate.open();
    assert_eq!(first.await.unwrap(), 1);
    assert_eq!(shop.smtp.mails().len(), 1);
}

/// PAR-298
#[tokio::test]
async fn a_real_mail_server_is_encrypted_checked_and_logged_in_to() {
    for (kind, tls) in [(SmtpTls::Implicit, Tls::Implicit), (SmtpTls::StartTls, Tls::StartTls)] {
        let server = MockSmtp::start_with(kind, true).await;
        let with = |roots: Vec<Vec<u8>>| {
            let mut config = config(&server);
            let MailWay::Smtp { server: to, .. } = &mut config.mail else { panic!("SMTP") };
            (to.tls, to.login) = (tls, Some((server.user().to_owned(), secret(server.password()))));
            config.testing.roots = roots;
            config
        };
        let trusted = with(vec![TestCa::shared().der().to_vec()]);
        let shop = Shop::open_with(|config| *config = trusted).await;
        queue(&shop, "budi@example.com", "one").await;
        shop.accounts.send_mail().await.unwrap();
        assert_eq!(server.mails().len(), 1, "{kind:?}: {:?}", row(&shop).await);

        let unknown = with(Vec::new());
        let shop = Shop::open_with(|config| *config = unknown).await;
        queue(&shop, "budi@example.com", "one").await;
        shop.accounts.send_mail().await.unwrap();
        assert_eq!(server.mails().len(), 1, "a certificate that nobody has signed is refused");
        assert_eq!(row(&shop).await.0, "queued");
    }
    // Somebody on the way who takes STARTTLS out of the server's answer gets neither the password nor the mail.
    let bare = MockSmtp::start_with(SmtpTls::Off, true).await;
    let mut wish = config(&bare);
    let MailWay::Smtp { server: to, .. } = &mut wish.mail else { panic!("SMTP") };
    (to.tls, to.login) = (Tls::StartTls, Some((bare.user().to_owned(), secret(bare.password()))));
    let shop = Shop::open_with(|config| *config = wish).await;
    queue(&shop, "budi@example.com", "one").await;
    shop.accounts.send_mail().await.unwrap();
    assert_eq!((bare.mails().len(), row(&shop).await.0.as_str()), (0, "queued"));
}

/// PAR-298
#[tokio::test]
async fn a_mail_service_gets_one_json_object_with_a_number_against_doubles() {
    use blance_testkit::serve;
    let answers = Arc::new(std::sync::Mutex::new(vec![200u16, 422, 503]));
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = seen.clone();
    let router = axum::Router::new().route(
        "/emails",
        axum::routing::post(move |headers: HeaderMap, body: axum::Json<serde_json::Value>| {
            log.lock().unwrap().push((headers, body.0));
            let status = answers.lock().unwrap().remove(0);
            async move { (http::StatusCode::from_u16(status).unwrap(), "budi@example.com is not good") }
        }),
    );
    let service = serve(router).await;
    let url = format!("{}/emails", service.url());
    let shop = Shop::open_with(|config| {
        let from = From {
            from: "Shop <no-reply@example.com>".parse().unwrap(),
            reply_to: Some("help@example.com".parse().unwrap()),
        };
        config.mail = MailWay::Http { from, url, token: secret("mail-token") };
    })
    .await;
    for (dedupe, state) in [("1", "sent"), ("2", "failed"), ("3", "queued")] {
        queue(&shop, "budi@example.com", dedupe).await;
        shop.accounts.send_mail().await.unwrap();
        assert_eq!(row(&shop).await.0, state);
    }
    let (headers, body) = seen.lock().unwrap()[0].clone();
    assert_eq!(headers["authorization"], "Bearer mail-token");
    assert!(headers["idempotency-key"].to_str().unwrap().starts_with("out_"));
    assert_eq!((&body["to"], &body["reply_to"]), (&json!(["budi@example.com"]), &json!("help@example.com")));
    assert!(body["text"].as_str().unwrap().contains("123456") && body["html"].as_str().unwrap().contains("<p"));
}

#[tokio::test]
async fn without_mail_old_codes_are_still_wiped() {
    let shop = Shop::open_with(|config| config.mail = MailWay::Off).await;
    queue(&shop, "budi@example.com", "one").await;
    assert_eq!(shop.accounts.send_mail().await.unwrap(), 0);
    assert_eq!(row(&shop).await.0, "queued");
    shop.db.clock.advance(minutes(61));
    shop.accounts.send_mail().await.unwrap();
    assert_eq!(row(&shop).await, ("expired".to_owned(), 0, None, true));
}

/// E44: nothing secret in what a mail leaves behind.
#[tokio::test]
async fn nothing_readable_stays_in_the_database() {
    let shop = Shop::open().await;
    let _ayu = shop.db.operator("ayu", Role::Owner).await;
    let mut browser = Browser::new("198.51.100.7");
    super::sign_up::begin(&shop, &mut browser, sign_up_form("budi")).await.unwrap();
    let code = {
        shop.settle().await;
        shop.smtp.mails()[0].code(6).unwrap()
    };
    super::sign_up::finish(&shop, &mut browser, &code).await.unwrap();
    shop.db.store.checkpoint().await.unwrap();
    let file = std::fs::read(shop.db.path()).unwrap();
    let session = browser.cookies["__Host-session"].clone();
    for secret in [PASSWORD, "budi@example.com", "$argon2id$", session.as_str()] {
        assert!(!file.windows(secret.len()).any(|part| part == secret.as_bytes()), "{secret}");
    }
}
