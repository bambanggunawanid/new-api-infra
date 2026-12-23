use std::time::Duration;

use blance_testkit::{Gate, MockSmtp, SmtpStage, SmtpTls, SmtpTrouble, TestCa};
use lettre::message::{Mailbox, MultiPart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Certificate, CertificateStore, Tls, TlsParameters};
use lettre::{AsyncSmtpTransport, AsyncTransport as _, Message, Tokio1Executor};

const TEXT: &str =
    "Kode Anda 482913.\n\nBuka https://localhost:1/verify?t=abc_DEF-1. Terima kasih, \u{e9}t\u{e9} \u{1f642}";

type Mailer = AsyncSmtpTransport<Tokio1Executor>;

fn mailer(smtp: &MockSmtp, tls: SmtpTls, password: Option<&str>) -> Mailer {
    let ca = Certificate::from_der(TestCa::shared().der().to_vec()).unwrap();
    let trust = || {
        let params = TlsParameters::builder(smtp.host().to_owned()).certificate_store(CertificateStore::None);
        params.add_root_certificate(ca.clone()).build_rustls().unwrap()
    };
    let tls = match tls {
        SmtpTls::Off => Tls::None,
        SmtpTls::StartTls => Tls::Required(trust()),
        SmtpTls::Implicit => Tls::Wrapper(trust()),
    };
    let mut builder = Mailer::builder_dangerous(smtp.host()).port(smtp.port()).tls(tls);
    if let Some(password) = password {
        builder = builder.credentials(Credentials::new(smtp.user().to_owned(), password.to_owned()));
    }
    builder.timeout(Some(Duration::from_secs(5))).build()
}

fn mail(to: &str) -> Message {
    let address = |text: &str| text.parse::<Mailbox>().unwrap();
    Message::builder()
        .from(address("Blance <hello@example.test>"))
        .to(address(to))
        .subject("Kode masuk Anda: \u{e9}t\u{e9} sudah tiba dan ini baris yang cukup panjang untuk dilipat")
        .multipart(MultiPart::alternative_plain_html(TEXT.to_owned(), format!("<p>{TEXT}</p>\n<p>.</p>")))
        .unwrap()
}

#[tokio::test]
async fn a_mail_arrives_and_can_be_read() {
    let smtp = MockSmtp::start().await;
    mailer(&smtp, SmtpTls::Off, None).send(mail("Rina <rina@example.test>")).await.unwrap();
    let mail = smtp.wait_for("rina@example.test", 1).await;
    assert_eq!((mail.from.as_str(), mail.to.as_slice()), ("hello@example.test", &["rina@example.test".to_owned()][..]));
    assert_eq!(
        mail.subject(),
        "Kode masuk Anda: \u{e9}t\u{e9} sudah tiba dan ini baris yang cukup panjang untuk dilipat"
    );
    assert_eq!(mail.text().trim_end(), TEXT);
    assert!(mail.html().contains("<p>.</p>"), "a dot alone on a line does not end the mail: {}", mail.html());
    assert_eq!(mail.code(6).as_deref(), Some("482913"));
    assert_eq!(mail.links(), ["https://localhost:1/verify?t=abc_DEF-1"]);
    assert!(mail.header("From").unwrap().contains("Blance"));
    assert!(smtp.mails_to("nobody@example.test").is_empty());
    assert!(!format!("{mail:?}").contains("482913"));
}

#[tokio::test]
async fn login_and_encryption_are_enforced() {
    for tls in [SmtpTls::Off, SmtpTls::StartTls, SmtpTls::Implicit] {
        let smtp = MockSmtp::start_with(tls, true).await;
        let error = mailer(&smtp, tls, None).send(mail("a@example.test")).await.unwrap_err();
        assert!(error.is_permanent(), "{error}");
        let error = mailer(&smtp, tls, Some("wrong")).send(mail("a@example.test")).await.unwrap_err();
        assert!(error.is_permanent(), "{error}");
        assert!(smtp.mails().is_empty());
        mailer(&smtp, tls, Some(smtp.password())).send(mail("a@example.test")).await.unwrap();
        assert_eq!(smtp.mails().len(), 1);
    }
    // Without encryption the server that asks for it takes nothing.
    let smtp = MockSmtp::start_with(SmtpTls::StartTls, false).await;
    assert!(mailer(&smtp, SmtpTls::Off, None).send(mail("a@example.test")).await.is_err());
}

#[tokio::test]
async fn every_trouble_happens_at_its_stage() {
    use SmtpStage::{Connect, Content, Data, Login, Recipient, Sender};
    let smtp = MockSmtp::start().await;
    let send = |to: &str| {
        let (mailer, mail) = (mailer(&smtp, SmtpTls::Off, Some(smtp.password())), mail(to));
        async move { mailer.send(mail).await }
    };
    for stage in [Connect, Login, Sender, Recipient, Data, Content] {
        smtp.trouble(stage, SmtpTrouble::Refuse(451, "4.3.0 Try later".to_owned()));
        assert!(send("a@example.test").await.unwrap_err().is_transient(), "{stage:?}");
        smtp.trouble(stage, SmtpTrouble::Refuse(550, "5.1.1 No such user".to_owned()));
        assert!(send("a@example.test").await.unwrap_err().is_permanent(), "{stage:?}");
        smtp.trouble(stage, SmtpTrouble::BreakOff);
        let error = send("a@example.test").await.unwrap_err();
        assert!(!error.is_permanent() && !error.is_transient(), "{stage:?}: {error}");
        assert!(smtp.mails().is_empty(), "{stage:?}");
    }
    smtp.trouble(Content, SmtpTrouble::LoseAnswer);
    assert!(send("lost@example.test").await.is_err());
    assert_eq!(smtp.mails_to("lost@example.test").len(), 1);

    let gate = Gate::new();
    smtp.trouble(Data, SmtpTrouble::Hold(gate.clone()));
    let sending = tokio::spawn(send("held@example.test"));
    gate.reached().await;
    assert!(smtp.mails_to("held@example.test").is_empty());
    gate.open();
    sending.await.unwrap().unwrap();
    smtp.trouble(Content, SmtpTrouble::Slow(Duration::from_millis(20)));
    send("held@example.test").await.unwrap();
    assert_eq!(smtp.wait_for("held@example.test", 2).await.code(6).as_deref(), Some("482913"));

    smtp.always(Connect, SmtpTrouble::Refuse(421, "Not now".to_owned()));
    for _ in 0..2 {
        assert!(send("a@example.test").await.is_err());
    }
    smtp.heal();
    send("a@example.test").await.unwrap();
}
