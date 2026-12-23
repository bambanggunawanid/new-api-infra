//! E44: what people type is in no log line, also when things go wrong.

use std::io;
use std::sync::Mutex;

use blance_accounts::people::Begun;
use blance_testkit::{SmtpStage, SmtpTrouble};

use super::password::follow;
use super::sign_up::{begin, finish};
use super::*;

#[derive(Clone, Default)]
struct Lines(Arc<Mutex<Vec<u8>>>);

impl io::Write for Lines {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn nothing_that_people_type_is_written_to_the_log() {
    let lines = Lines::default();
    let writer = lines.clone();
    // For the whole process: the database and the hashing work on threads of their own. Every test has its own process.
    let subscriber = tracing_subscriber::fmt()
        .with_env_filter("trace,hyper=off,h2=off")
        .with_writer(move || writer.clone())
        .finish();
    let _ = tracing::subscriber::set_global_default(subscriber);

    let shop = Shop::open().await;
    let mut browser = Browser::new("198.51.100.7");
    shop.smtp.trouble(SmtpStage::Recipient, SmtpTrouble::Refuse(451, "not now, <zulkarnaen@example.com>".to_owned()));
    let password = "Zebra-Quokka-Numbat";
    let mut form = sign_up_form("zulkarnaen");
    form.password = secret(password);
    begin(&shop, &mut browser, form).await.unwrap();
    shop.settle().await;
    shop.db.clock.advance(minutes(1));
    shop.settle().await;
    let code = shop.smtp.mails_to("zulkarnaen@example.com")[0].code(6).unwrap();
    finish(&shop, &mut browser, &code).await.unwrap();
    let wrong = "Zebra-Quokka-Wrong1";
    shop.sign_in(&mut Browser::new("198.51.100.8"), "zulkarnaen@example.com", wrong).await.unwrap_err();
    shop.accounts.forgot("zulkarnaen@example.com", "", &browser.net).await.unwrap();
    shop.settle().await;
    let link = shop.smtp.mails_to("zulkarnaen@example.com").last().unwrap().links()[0].clone();
    let mut other = Browser::new("198.51.100.9");
    follow(&shop, &mut other, Begun::Reset, &link).await;
    let stranger = other.stranger();
    println!("{stranger:?} {:?}", shop.accounts.sign_up_waiting(&stranger).await);
    let new = "Zebra-Quokka-Second";
    shop.accounts.reset_password(&stranger, &secret(new), &other.net).await.unwrap();

    let log = String::from_utf8(lines.0.lock().unwrap().clone()).unwrap();
    assert!(log.contains("a mail did not go out"), "the log is caught: {log}");
    let session = &browser.cookies["__Host-session"];
    let reset = link.split("?t=").nth(1).unwrap();
    for typed in ["Zebra", "zulkarnaen", code.as_str(), session, reset, "argon2id"] {
        assert!(!log.contains(typed), "{typed} is in the log:\n{log}");
    }
}
