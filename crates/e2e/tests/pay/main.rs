//! Payments and top-up codes through the finished server: what was paid becomes credit once, whatever is lost, forged, late or
//! killed in between (E21 to E28).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test ends with the reason")]

mod callbacks;
mod codes;
mod crash;
mod decide;
mod limits;
mod once;
mod restore;

use std::ops::Deref;
use std::time::Duration;

use blance_e2e::{PATIENCE, Person, Plan, Stack, Visitor};
use blance_testkit::eventually;
use blance_testkit::pay::{Reply, Till};

const MINUTE: Duration = Duration::from_secs(60);

/// The three providers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum By {
    Tripay,
    Duitku,
    Oxapay,
}

const ALL: [By; 3] = [By::Tripay, By::Duitku, By::Oxapay];

impl By {
    const fn name(self) -> &'static str {
        match self {
            Self::Tripay => "tripay",
            Self::Duitku => "duitku",
            Self::Oxapay => "oxapay",
        }
    }

    /// What the customer chooses for Rp 100.000.
    fn choice(self) -> Vec<(&'static str, &'static str)> {
        let more: &[_] = match self {
            Self::Tripay => &[("method", "QRIS")],
            Self::Duitku => &[("method", "BANK")],
            Self::Oxapay => &[("method", "CRYPTO"), ("crypto_notice", "yes")],
        };
        [&[("amount", "100000")], more].concat()
    }

    /// Crypto is not offered in Indonesia.
    const fn country(self) -> &'static str {
        if matches!(self, Self::Oxapay) { "SG" } else { "ID" }
    }

    /// What somebody hears whose message has no signature of this provider, and in which form.
    const fn no_signature(self) -> (&'static str, &'static str) {
        match self {
            Self::Tripay => (r#"{"success":false,"message":"Invalid signature"}"#, "application/json"),
            Self::Duitku => ("Invalid signature", "text/plain; charset=utf-8"),
            Self::Oxapay => ("invalid signature", "text/plain; charset=utf-8"),
        }
    }

    /// The word with which the provider hears that all is well.
    const fn thanks(self) -> &'static str {
        match self {
            Self::Tripay => r#"{"success":true}"#,
            Self::Duitku => "OK",
            Self::Oxapay => "ok",
        }
    }
}

/// The service with one provider, and Budi, who is signed in and has no credit.
struct Shop {
    stack: Stack,
    by: By,
    budi: Person,
    visitor: Visitor,
}

impl Deref for Shop {
    type Target = Stack;

    fn deref(&self) -> &Stack {
        &self.stack
    }
}

impl Shop {
    async fn open(by: By) -> Self {
        let bank = if by == By::Duitku { "duitku" } else { "tripay" };
        let stack = Plan { bank, ..Plan::default() }.start().await;
        let budi = stack.customer_with_credit("budi", 0).await;
        let mut visitor = stack.visitor();
        visitor.headers.push(("x-test-country", by.country().to_owned()));
        visitor.sign_in(&budi).await;
        Self { stack, by, budi, visitor }
    }

    fn till(&self) -> &Till {
        match self.by {
            By::Tripay => &self.outside.tripay,
            By::Duitku => &self.outside.duitku,
            By::Oxapay => &self.outside.oxapay,
        }
    }

    /// Starts a payment of Rp 100.000 with the page for it and returns its number.
    async fn order(&mut self) -> String {
        self.visitor.get("/app/money").await;
        let sent = self.visitor.send("/app/money", &self.by.choice()).await;
        sent.leads_to().rsplit('/').next().unwrap().to_owned()
    }

    /// The provider tells us how a payment stands.
    async fn tell(&self, order: &str) -> Reply {
        self.till().callback(order).send().await
    }

    async fn text(&self, sql: String) -> String {
        self.db.one(sql).await
    }

    async fn state(&self, order: &str) -> String {
        self.text(format!("SELECT state FROM orders WHERE id = '{order}'")).await
    }

    async fn is_state(&self, order: &str, state: &str) {
        eventually(PATIENCE, || async { self.state(order).await == state }).await;
    }

    async fn count(&self, what: &str) -> i64 {
        self.db.one(format!("SELECT count(*) FROM {what}")).await
    }

    /// Whole rupiah.
    async fn balance(&self) -> i64 {
        self.db.one(format!("SELECT balance / 1000000 FROM wallets WHERE user_id = {}", self.budi.buyer.user.0)).await
    }

    /// Every rule of the books, and each payment counted once.
    async fn is_sound(&self) {
        self.db.is_sound().await;
        let twice = "(SELECT ref FROM ledger GROUP BY kind, ref HAVING count(*) > 1)";
        assert_eq!(self.count(twice).await, 0);
    }
}
