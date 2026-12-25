//! A small shop for cases: one customer, one model, one key, and the questions about them.

use blance_common::{Id, Ms};
use blance_money::{Ask, Usage};
use blance_shapes::{Code, Endpoint};
use blance_store::ledger::{self, Admission, Reserve, Settle};
use blance_store::switches::{self, NewSwitch, Target};
use blance_testkit::{Buyer, NewRefusals, TestDb, TestKey, TestModel};
use blance_views::{KeyFilter, RequestFilter, RequestPage};

use crate::RP;

pub struct Shop {
    pub db: TestDb,
    pub rina: Buyer,
    pub key: TestKey,
    pub model: TestModel,
}

/// Credit of Rp 100.000 and a key with a cap of Rp 50.000.
pub async fn shop() -> Shop {
    shop_with(100_000).await
}

pub async fn shop_with(credit: i64) -> Shop {
    let db = TestDb::new();
    let rina = db.customer_with("rina", |new| new.credit = RP(credit)).await;
    let provider = db.provider_with("Anthropic", |_| ()).await;
    let model = db.model("claude-sonnet-5-6", provider).await;
    let key = db.key(&rina).await;
    Shop { db, rina, key, model }
}

/// A price of Rp 1 for each token.
pub fn out(tokens: u64) -> Usage {
    Usage { output: tokens, ..Usage::default() }
}

impl Shop {
    pub async fn home(&self) -> blance_views::Home {
        let who = self.db.customer_now(self.rina.user).await;
        self.db.read(move |c| blance_views::home(c, &who)).await
    }

    pub async fn floor(&self) -> blance_shapes::Floor {
        let who = self.rina.customer.clone();
        self.db.read(move |c| blance_views::floor(c, &who)).await
    }

    pub async fn keys(&self, filter: KeyFilter) -> blance_views::Keys {
        let who = self.rina.customer.clone();
        self.db.read(move |c| blance_views::keys(c, &who, &filter)).await
    }

    pub async fn page(&self, key: &TestKey) -> blance_views::KeyPage {
        let (who, id) = (self.rina.customer.clone(), key.id);
        self.db.read(move |c| blance_views::key(c, &who, id, 7)).await
    }

    pub async fn key_floor(&self, key: &TestKey) -> blance_shapes::Floor {
        let (who, id) = (self.rina.customer.clone(), key.id);
        self.db.read(move |c| blance_views::key_floor(c, &who, id)).await
    }

    pub async fn requests(&self, filter: RequestFilter) -> blance_views::Requests {
        let who = self.rina.customer.clone();
        self.db.read(move |c| blance_views::requests(c, &who, &filter, None, 50)).await
    }

    pub async fn detail(&self, request: blance_common::RequestId) -> blance_views::RequestDetail {
        let who = self.rina.customer.clone();
        let ask = move |c: &blance_store::Conn| {
            let id = c.query_row("SELECT public_id FROM requests WHERE id = ?1", [request], |r| r.get(0))?;
            blance_views::request(c, &who, id)
        };
        let RequestPage::Request(detail) = self.db.read(ask).await else { panic!("it was refused") };
        *detail
    }

    pub async fn end(&self, settle: Settle) -> ledger::Settled {
        self.db.write(move |tx| ledger::settle(tx, &settle)).await
    }

    /// Requests that were refused for the cap at these moments.
    pub async fn refuse(&self, key: &TestKey, at: Vec<Ms>) {
        let new = NewRefusals {
            key: Some(key.row),
            code: Code::KeyCap,
            model: self.model.slug.clone(),
            at,
            tokens: None,
            limit: None,
            needed: None,
            left: None,
        };
        self.db.refusals(self.rina.user, new).await;
    }

    /// Asks the ledger as the relay does.
    pub async fn ask(&self, key: &TestKey, ask: Ask) -> Admission {
        let reserve = Reserve {
            id: Id::random(),
            key: key.row,
            model: self.model.id,
            provider: self.model.provider,
            price: self.model.price,
            endpoint: Endpoint::Messages,
            streamed: true,
            ask,
            country: None,
            ip: None,
            client: None,
        };
        self.db.write(move |tx| ledger::reserve(tx, &reserve)).await
    }

    pub async fn switch(&self, target: Target) {
        let new = NewSwitch {
            target,
            reason: "for a test".to_owned(),
            public_text: Some("We are working on it.".to_owned()),
            stop_running: false,
            until: None,
        };
        self.db.write(move |tx| switches::set(tx, &new, "operator:ayu")).await;
    }
}
