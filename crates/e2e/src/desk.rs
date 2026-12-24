//! An operator at the console, with the second factor at hand.

use std::path::Path;
use std::time::Duration;

use blance_common::random_base62;
use blance_testkit::authenticator_code;

use crate::visitor::{Got, Visitor};
use crate::{OPERATOR_PASSWORD, Slot, Stack};

/// Somebody who runs the service and is signed in.
pub struct Desk<'a> {
    pub visitor: Visitor,
    stack: &'a Stack,
    secret: String,
    name: String,
}

impl Stack {
    /// An owner who has come with an invitation from the machine and can type fresh codes.
    pub async fn desk(&self, name: &str) -> Desk<'_> {
        self.desk_on(Slot::Blue, name, self.folder()).await
    }

    /// Somebody who helps: 30-accounts.md 12 lists what they may do.
    pub async fn staff(&self, name: &str) -> Desk<'_> {
        self.invited(Slot::Blue, &["operator", "invite", name, "--role", "staff"], self.folder()).await
    }

    /// The same at a server that works on another folder, for example a copy that came back.
    pub async fn desk_on(&self, slot: Slot, name: &str, data: &Path) -> Desk<'_> {
        self.invited(slot, &["operator", "invite", name], data).await
    }

    async fn invited(&self, slot: Slot, invite: &[&str], data: &Path) -> Desk<'_> {
        let (name, data) = (invite[2], [("BLANCE_DATA", data.to_str().unwrap())]);
        let said = self.command_with(slot, invite, &data, "").await.good();
        let link = said.lines().find(|line| line.starts_with("http")).expect("the address of the invitation");
        let mut visitor = self.ops_visitor();
        let got = visitor.get(link).await;
        visitor.follow(got).await;
        let got = visitor.send("/invite", &[("password", OPERATOR_PASSWORD)]).await;
        let secret = visitor.follow(got).await.text("#secret");
        let page = visitor.send("/setup-2fa", &[("code", &authenticator_code(&secret, self.now()))]).await;
        assert!(page.status < 400, "{name} sets up the second factor: {}", page.words());
        visitor.get("/").await;
        Desk { visitor, stack: self, secret, name: name.to_owned() }
    }
}

impl Desk<'_> {
    pub async fn page(&mut self, path: &str) -> Got {
        let got = self.visitor.get(path).await;
        assert_eq!(got.status, 200, "{path}: {}", got.words());
        got
    }

    /// Signs in again: a session ends after half an hour without a click, and after a working day.
    pub async fn sign_in(&mut self) {
        self.visitor.cookies.clear();
        self.visitor.get("/login").await;
        let got = self.visitor.send("/login", &[("name", &self.name), ("password", OPERATOR_PASSWORD)]).await;
        self.visitor.follow(got).await;
        let code = self.code().await;
        let got = self.visitor.send("/login/code", &[("code", &code)]).await;
        assert_eq!(got.status, 303, "{} signs in again: {}", self.name, got.words());
    }

    /// A code that was never used: each works once, so half a minute passes.
    pub async fn code(&self) -> String {
        self.stack.advance(Duration::from_secs(30)).await;
        authenticator_code(&self.secret, self.stack.now())
    }

    /// Goes through an action as a person does: the form, the review, the change with a fresh code. Returns the message on
    /// the page after it.
    pub async fn act(&mut self, path: &str, fields: &[(&str, &str)]) -> String {
        self.page(path).await;
        let action = path.split('?').next().unwrap();
        self.act_at(action, fields).await
    }

    /// The same for a form of the page that is open.
    pub async fn act_at(&mut self, action: &str, fields: &[(&str, &str)]) -> String {
        let once = random_base62(22);
        let review = [fields, &[("go", "review"), ("_once", once.as_str())]].concat();
        let mut got = self.visitor.send(action, &review).await;
        if got.status != 303 {
            assert!(got.status == 200 || got.count("#code") > 0, "{action}: {} {}", got.status, got.words());
            let code = self.code().await;
            let done = [fields, &[("go", "do"), ("_once", once.as_str()), ("code", code.as_str())]].concat();
            got = self.visitor.send(action, &done).await;
        }
        let to = got.leads_to().to_owned();
        self.page(&to).await.text(".flash")
    }
}
