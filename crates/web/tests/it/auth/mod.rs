//! The pages before the console, as people meet them.

mod first;
mod look;
mod mails;
mod password;
pub mod programs;
mod sign_in;
mod sign_up;
mod states;
mod takeover;
mod walls;

use crate::stage::{Agent, Got, Stage};

/// Signs somebody up as far as the code, and gives the page that waits for it.
pub async fn sign_up(agent: &mut Agent, name: &str, email: &str) -> Got {
    agent.get("/signup").await;
    let got = agent.send("/signup", &form(name, email)).await;
    agent.follow(got).await
}

/// What somebody fills in who makes no mistake.
pub fn form<'a>(name: &'a str, email: &'a str) -> [(&'static str, &'a str); 5] {
    [
        ("username", name),
        ("email", email),
        ("password", "nasi goreng tanpa kecap"),
        ("account_kind", "person"),
        ("terms", "yes"),
    ]
}

/// The newest mail to an address, after all mail is out.
pub async fn mail(stage: &Stage, address: &str) -> blance_testkit::Mail {
    stage.settle().await;
    stage.smtp.mails_to(address).pop().unwrap_or_else(|| panic!("a mail to {address}"))
}

/// The newest mail to an address that has this in its text. Several can leave at the same moment.
pub async fn mail_with(stage: &Stage, address: &str, part: &str) -> blance_testkit::Mail {
    stage.settle().await;
    let all = stage.smtp.mails_to(address);
    all.into_iter()
        .rfind(|mail| mail.text().contains(part))
        .unwrap_or_else(|| panic!("a mail to {address} with {part}"))
}

/// The path of the first link that contains `part`.
pub fn link(mail: &blance_testkit::Mail, part: &str) -> String {
    mail.links()
        .into_iter()
        .find(|link| link.contains(part))
        .unwrap_or_else(|| panic!("a link with {part}: {}", mail.text()))
}
