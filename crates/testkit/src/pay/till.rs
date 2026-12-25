use std::fmt;
use std::ops::Deref;
use std::sync::{Arc, Mutex, OnceLock};

use blance_common::{SharedClock, SystemClock};
use http::Method;
use serde_json::Value;

use super::callback::Callback;
use super::checkout;
use super::deal::{Deal, PayState};
use super::{duitku, oxapay, tripay};
use crate::net::{Call, Fault, Faults, Options, Reply, Server, json_answer, lock};

/// What a provider is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    /// A new payment.
    Create,
    /// How one payment stands.
    Read,
    /// The list of payments.
    List,
    /// The channels of the merchant.
    Channels,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Provider {
    Tripay,
    Duitku,
    Oxapay,
}

/// The merchant's data at a provider.
#[derive(Clone, Debug)]
pub(crate) struct Merchant {
    pub(crate) code: &'static str,
    pub(crate) api_key: &'static str,
    /// Signs. Only Tripay has one of its own.
    pub(crate) private_key: &'static str,
}

pub(crate) struct Books {
    pub(crate) provider: Provider,
    pub(crate) merchant: Merchant,
    pub(crate) deals: Mutex<Vec<Deal>>,
    faults: Faults<Operation>,
    clock: Mutex<SharedClock>,
    /// `http://127.0.0.1:<port>`, known once the server runs.
    pub(crate) own_url: OnceLock<String>,
    pub(crate) client: reqwest::Client,
}

impl Books {
    /// Unix seconds.
    pub(crate) fn now(&self) -> i64 {
        self.now_millis() / 1_000
    }

    pub(crate) fn now_millis(&self) -> i64 {
        lock(&self.clock).now().get()
    }

    pub(crate) fn find(&self, fits: impl Fn(&Deal) -> bool) -> Option<Deal> {
        lock(&self.deals).iter().find(|deal| fits(deal)).cloned()
    }

    /// Keeps a new payment. `false`: the order number was used before.
    pub(crate) fn add(&self, deal: Deal) -> bool {
        let mut deals = lock(&self.deals);
        let new = deals.iter().all(|known| known.order != deal.order);
        if new {
            deals.push(deal);
        }
        new
    }

    pub(crate) fn change(&self, order: &str, change: impl FnOnce(&mut Deal)) {
        let mut deals = lock(&self.deals);
        let deal = deals.iter_mut().find(|deal| deal.order == order);
        change(deal.unwrap_or_else(|| panic!("the provider has no payment for {order}")));
    }

    pub(crate) fn set(&self, order: &str, state: PayState) {
        let now = self.now();
        self.change(order, |deal| {
            deal.state = state;
            if state == PayState::Paid {
                deal.paid_at = Some(now);
            }
        });
    }

    pub(crate) fn checkout_url(&self, reference: &str) -> String {
        format!("{}/checkout/{reference}", self.own_url.get().map(String::as_str).unwrap_or_default())
    }

    async fn handle(self: Arc<Self>, call: Call) -> Reply {
        if call.path.starts_with("/checkout/") {
            return Ok(checkout::handle(&self, &call).await);
        }
        let base = self.provider.base();
        let path = call.path.strip_prefix(base).unwrap_or_default().to_owned();
        let Some(operation) = self.provider.operation(&call.method, &path) else {
            return Ok(json_answer(404, &serde_json::json!({"message": "Not found"})).response());
        };
        let work = || match self.provider {
            Provider::Tripay => tripay::answer(&self, operation, &call),
            Provider::Duitku => duitku::answer(&self, operation, &call),
            Provider::Oxapay => oxapay::answer(&self, operation, &call, &path),
        };
        self.faults.run(operation, work).await
    }
}

impl Provider {
    fn base(self) -> &'static str {
        match self {
            Self::Tripay => "/api-sandbox",
            Self::Duitku => "",
            Self::Oxapay => "/v1",
        }
    }

    fn operation(self, method: &Method, path: &str) -> Option<Operation> {
        let get = *method == Method::GET;
        let post = *method == Method::POST;
        match self {
            Self::Tripay => match path {
                "/transaction/create" if post => Some(Operation::Create),
                "/transaction/detail" if get => Some(Operation::Read),
                "/merchant/transactions" if get => Some(Operation::List),
                "/merchant/payment-channel" if get => Some(Operation::Channels),
                _ => None,
            },
            Self::Duitku => match path {
                "/api/merchant/createInvoice" if post => Some(Operation::Create),
                "/api/merchant/transactionStatus" if post => Some(Operation::Read),
                _ => None,
            },
            Self::Oxapay => match path {
                "/payment/invoice" if post => Some(Operation::Create),
                "/payment" if get => Some(Operation::List),
                _ if get && path.starts_with("/payment/") => Some(Operation::Read),
                _ => None,
            },
        }
    }
}

/// What the three providers have in common.
pub struct Till {
    server: Server,
    books: Arc<Books>,
}

impl Deref for Till {
    type Target = Server;

    fn deref(&self) -> &Server {
        &self.server
    }
}

impl fmt::Debug for Till {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} at {}", self.books.provider, self.base_url())
    }
}

impl Till {
    pub(crate) async fn start(provider: Provider, merchant: Merchant) -> Self {
        let books = Arc::new(Books {
            provider,
            merchant,
            deals: Mutex::new(Vec::new()),
            faults: Faults::default(),
            clock: Mutex::new(Arc::new(SystemClock)),
            own_url: OnceLock::new(),
            client: crate::plain_client(),
        });
        let own = Arc::clone(&books);
        let server = Server::start(Options { most_body: 2 << 20, ..Options::default() }, move |call| {
            let books = Arc::clone(&own);
            async move { books.handle(call).await }
        })
        .await;
        books.own_url.get_or_init(|| server.url());
        Self { server, books }
    }

    /// The address to give to the code under test instead of the provider's own.
    pub fn base_url(&self) -> String {
        format!("{}{}", self.server.url(), self.books.provider.base())
    }

    /// Takes the time from this clock instead of the system. Needed when the code under test has a test clock.
    pub fn use_clock(&self, clock: SharedClock) {
        *lock(&self.books.clock) = clock;
    }

    /// Every payment, oldest first.
    pub fn deals(&self) -> Vec<Deal> {
        lock(&self.books.deals).clone()
    }

    /// The payment for one of our order numbers. Ends the test when there is none.
    pub fn deal(&self, order: &str) -> Deal {
        self.books
            .find(|deal| deal.order == order)
            .unwrap_or_else(|| panic!("the provider has no payment for {order}; it has {:?}", self.deals()))
    }

    /// Adds a payment that the code under test has never asked for, for example one that was lost by a restore.
    pub fn add(&self, order: &str, amount: i64, state: PayState) -> Deal {
        let now = self.books.now();
        let deal = Deal {
            order: order.to_owned(),
            reference: self.books.provider.new_reference(),
            amount,
            state,
            method: if self.books.provider == Provider::Tripay { "QRIS2".to_owned() } else { String::new() },
            callback_url: String::new(),
            return_url: String::new(),
            created_at: now,
            expires_at: now + 3_600,
            paid_at: (state == PayState::Paid).then_some(now),
            signature_version: 1,
            received: 10_000,
            request: Value::Null,
            reads_as: None,
        };
        assert!(self.books.add(deal.clone()), "there is already a payment for {order}");
        deal
    }

    /// Moves a payment. No callback is sent.
    pub fn set(&self, order: &str, state: PayState) {
        self.books.set(order, state);
    }

    /// The customer pays the whole amount. No callback is sent.
    pub fn pay(&self, order: &str) {
        self.set(order, PayState::Paid);
    }

    /// Changes what the provider answers when it is asked about this payment, alone or in the list. Callbacks stay
    /// as they are.
    ///
    /// `till.reads_as("TU-…", |data| data["amount"] = 1.into())`
    pub fn reads_as(&self, order: &str, change: impl Fn(&mut Value) + Send + Sync + 'static) {
        self.books.change(order, |deal| deal.reads_as = Some(Arc::new(change)));
    }

    /// The next call of this kind goes wrong. Several faults are met one after the other.
    pub fn fault(&self, at: Operation, fault: Fault) {
        self.books.faults.once(at, fault);
    }

    /// Every call of this kind goes wrong until [`Till::heal`].
    pub fn always(&self, at: Operation, fault: Fault) {
        self.books.faults.always(at, fault);
    }

    /// Forgets all faults.
    pub fn heal(&self) {
        self.books.faults.clear();
    }

    /// Prepares the message the provider would send now about this payment.
    pub fn callback(&self, order: &str) -> Callback {
        Callback::new(Arc::clone(&self.books), self.deal(order))
    }

    pub(crate) fn merchant(&self) -> &Merchant {
        &self.books.merchant
    }

    pub(crate) fn edit(&self, order: &str, change: impl FnOnce(&mut Deal)) {
        self.books.change(order, change);
    }
}
