//! The payment providers behind one interface. An adapter speaks a provider's format and nothing else: it never touches
//! the database and never decides whether credit is added.

mod duitku;
mod oxapay;
pub(crate) mod sign;
#[cfg(test)]
mod tests;
mod tripay;
mod web;

use blance_common::{Ms, OrderId, SharedClock};
use blance_money::Micros;
use blance_store::names::{PayMode, PayProvider};
use bytes::Bytes;
use http::HeaderMap;
use serde_json::Value;

pub use duitku::Duitku;
pub use oxapay::Oxapay;
pub use tripay::Tripay;

use crate::Order;
use crate::config::Config;
use crate::number;

/// One of the providers. An enum, because async methods cannot be called through `dyn`.
pub enum Adapters {
    Tripay(Tripay),
    Duitku(Duitku),
    Oxapay(Oxapay),
}

/// Who pays, as far as the provider must know. OxaPay is told nothing of it (PAR-242).
#[derive(Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Contact {
    /// The account's user name.
    #[serde(skip)]
    pub name: String,
    pub email: String,
    pub phone: Option<String>,
}

impl std::fmt::Debug for Contact {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Contact([private])")
    }
}

/// A way to pay inside a provider: a bank, QRIS, an e-wallet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Channel {
    /// The provider's code, also the name of our own picture of it: `QRIS2`.
    pub code: String,
    pub name: String,
    /// `Virtual Account`, `E-Wallet`
    pub group: String,
    /// The least and the most in whole rupiah; 0: no limit of its own.
    pub least: i64,
    pub most: i64,
    /// The payment request goes to a phone, so its number is needed.
    pub needs_phone: bool,
}

/// A payment page the provider has made.
#[derive(Clone, Debug)]
pub struct Checkout {
    pub reference: String,
    pub link: String,
    pub pay_code: Option<String>,
    pub qr_text: Option<String>,
    pub expires_at: Option<Ms>,
    pub fee: Option<Micros>,
    /// What is worth keeping of the answer.
    pub record: Value,
}

/// How a payment stands, in our words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaymentState {
    Waiting,
    Paid,
    /// Crypto: less than the invoice arrived.
    Underpaid,
    /// Somebody accepted it by hand at the provider.
    Accepted,
    Expired,
    Failed,
    Refunded,
    /// A word that this version does not know. Nothing happens.
    Unknown,
}

impl PaymentState {
    /// Whether money has arrived, or may have.
    pub const fn means_money(self) -> bool {
        matches!(self, Self::Paid | Self::Underpaid | Self::Accepted | Self::Refunded)
    }
}

/// What a provider is asked about one payment.
#[derive(Clone, Debug)]
pub struct Question {
    pub order: OrderId,
    /// The provider's own number.
    pub reference: Option<String>,
    /// How the payment was made: the test system of a provider knows nothing of the real one.
    pub mode: PayMode,
    /// Whole rupiah of our order; `None`: the database does not have this order.
    pub rupiah: Option<i64>,
    pub expires_at: Ms,
}

/// The provider's own answer about a payment, fetched with our credentials. Only this can add credit.
#[derive(Clone, Debug)]
pub struct ProviderStatus {
    pub state: PaymentState,
    /// Our order number, as the provider has it.
    pub order: String,
    pub reference: String,
    /// Whole rupiah of the payment, never more than an amount may be; `None`: anything else, or another currency.
    pub amount: Option<i64>,
    pub is_rupiah: bool,
    /// The provider's word.
    pub word: String,
    pub fee: Option<Micros>,
    /// Crypto: what arrived, as a share of the invoice (`1` is all of it), and the transfers.
    pub received: Option<Received>,
    pub record: Value,
}

/// What arrived for a crypto invoice.
#[derive(Clone, Debug, Default)]
pub struct Received {
    pub(crate) share: Option<number::Decimal>,
    /// Something else than USDT or USDC was transferred.
    pub(crate) is_other_coin: bool,
    /// At least one transfer is confirmed.
    pub(crate) has_transfers: bool,
    pub(crate) facts: Value,
}

/// A message of a provider whose signature is right. It starts a question and decides nothing.
#[derive(Clone, Debug)]
pub struct Callback {
    pub order: String,
    pub reference: String,
    pub state: PaymentState,
    pub word: String,
    pub amount: Option<i64>,
    /// Real, but not about a payment of ours, for example a payout.
    pub is_other: bool,
    pub record: Value,
}

/// The message is not from the provider, or not for us.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct BadSignature(pub &'static str);

/// A line in a provider's own list of payments.
#[derive(Clone, Debug)]
pub struct ProviderPayment {
    pub order: String,
    pub reference: String,
    pub amount: Option<i64>,
    pub state: PaymentState,
    pub word: String,
    /// Who paid, masked: enough for an operator to recognise the customer.
    pub contact: String,
    pub record: Value,
}

/// A call to a provider that did not work.
#[derive(Clone, Debug, thiserror::Error)]
#[error("{text}")]
pub struct AdapterError {
    /// For the log and for operators; without secrets and personal data.
    pub text: String,
    /// Whether the request may have reached the provider: it may have done what was asked.
    pub sent: bool,
    /// The status of the answer, when there was one.
    pub status: Option<u16>,
    /// The provider wanted to send us to another address. Nobody follows (35-security.md 1).
    pub is_redirect: bool,
}

impl AdapterError {
    fn new(text: impl AsRef<str>, sent: bool, status: Option<u16>) -> Self {
        let text = crate::mask::scrub(text.as_ref()).chars().take(300).collect();
        Self { text, sent, status, is_redirect: status.is_some_and(|s| (300..400).contains(&s)) }
    }

    fn unsent(text: impl AsRef<str>) -> Self {
        Self::new(text, false, None)
    }

    /// The answer came, but makes no sense.
    fn odd(text: impl AsRef<str>) -> Self {
        Self::new(text, true, Some(200))
    }

    /// Whether the provider as a whole does not work for us, in contrast to a clear "no" about this one payment.
    pub(crate) fn is_outage(&self) -> bool {
        !matches!(self.status, Some(200 | 400 | 404 | 409 | 410 | 422))
    }

    /// The provider does not accept our key or our address: nothing works there until somebody repairs it.
    pub(crate) fn refuses_us(&self) -> bool {
        matches!(self.status, Some(401 | 403))
    }
}

/// What to tell the provider's server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnswerKind {
    Accepted,
    /// Real, but nothing for us to do; the provider shall not repeat it.
    Ignored,
    BadSignature,
    /// Please send it again later.
    TryAgain,
}

/// The answer to a callback, in the form that provider expects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CallbackAnswer {
    pub status: u16,
    pub content_type: &'static str,
    pub body: &'static str,
}

impl Adapters {
    /// Every provider whose keys are in the settings.
    pub(crate) fn connect(config: &Config, clock: &SharedClock) -> Result<Vec<Self>, AdapterError> {
        let mut all = Vec::new();
        if let Some(own) = &config.tripay {
            all.push(Self::Tripay(Tripay::new(own.clone(), config)?));
        }
        if let Some(own) = &config.duitku {
            all.push(Self::Duitku(Duitku::new(own.clone(), config, clock.clone())?));
        }
        if let Some(own) = &config.oxapay {
            all.push(Self::Oxapay(Oxapay::new(own.clone(), config)?));
        }
        Ok(all)
    }

    pub const fn name(&self) -> PayProvider {
        match self {
            Self::Tripay(_) => PayProvider::Tripay,
            Self::Duitku(_) => PayProvider::Duitku,
            Self::Oxapay(_) => PayProvider::Oxapay,
        }
    }

    pub const fn mode(&self) -> PayMode {
        match self {
            Self::Tripay(p) => p.mode(),
            Self::Duitku(p) => p.mode(),
            Self::Oxapay(p) => p.mode(),
        }
    }

    /// Whether the customer chooses the channel on our page. The others ask on their own page.
    pub const fn picks_channel(&self) -> bool {
        matches!(self, Self::Tripay(_))
    }

    /// Every channel we offer that is switched on at the provider, in our order.
    pub async fn channels(&self) -> Result<Vec<Channel>, AdapterError> {
        match self {
            Self::Tripay(p) => p.channels().await,
            Self::Duitku(_) | Self::Oxapay(_) => Ok(Vec::new()),
        }
    }

    /// Makes the payment page.
    pub async fn create(&self, order: &Order, contact: &Contact) -> Result<Checkout, AdapterError> {
        let checkout = match self {
            Self::Tripay(p) => p.create(order, contact).await,
            Self::Duitku(p) => p.create(order, contact).await,
            Self::Oxapay(p) => p.create(order).await,
        }?;
        let is_good = is_safe_page(&checkout.link, self.mode());
        let has_reference = (1..=100).contains(&checkout.reference.len());
        if is_good && has_reference {
            Ok(checkout)
        } else {
            Err(AdapterError::odd(format!("{} answered without a reference or a safe payment page", self.name())))
        }
    }

    /// Checks a callback over its raw bytes. `version` says which signature an order was made with.
    pub fn verify(
        &self,
        headers: &HeaderMap,
        body: &[u8],
        version: &dyn Fn(&str) -> Option<i64>,
    ) -> Result<Callback, BadSignature> {
        match self {
            Self::Tripay(p) => p.verify(headers, body),
            Self::Duitku(p) => p.verify(body, version),
            Self::Oxapay(p) => p.verify(headers, body),
        }
    }

    /// The order number a callback speaks of, before anything is checked. Good only for looking up how to check it.
    pub(crate) fn claimed_order(&self, body: &Bytes) -> Option<String> {
        match self {
            Self::Duitku(_) => duitku::claimed_order(body),
            Self::Tripay(_) | Self::Oxapay(_) => None,
        }
    }

    /// Asks how a payment stands.
    pub async fn read(&self, about: &Question) -> Result<ProviderStatus, AdapterError> {
        if about.mode != self.mode() {
            let text = format!("made in {} mode, but {} runs in {} mode now", about.mode, self.name(), self.mode());
            return Err(AdapterError { status: Some(404), ..AdapterError::unsent(text) });
        }
        match self {
            Self::Tripay(p) => p.read(about).await,
            Self::Duitku(p) => p.read(about).await,
            Self::Oxapay(p) => p.read(about).await,
        }
    }

    /// Whether the provider can be asked about this order: Duitku knows our number, the others only their own.
    pub(crate) const fn can_read(&self, about: &Question) -> bool {
        about.reference.is_some() || matches!(self, Self::Duitku(_))
    }

    /// Every payment made at the provider in this time for which money came, also a part. `None`: this provider has no list.
    pub async fn list(&self, from: Ms, to: Ms) -> Result<Option<Vec<ProviderPayment>>, AdapterError> {
        match self {
            Self::Tripay(p) => p.list(from, to).await.map(Some),
            Self::Oxapay(p) => p.list(from, to).await.map(Some),
            Self::Duitku(_) => Ok(None),
        }
    }

    /// How this provider's server is answered (table 4.4).
    pub const fn answer(&self, kind: AnswerKind) -> CallbackAnswer {
        const JSON: &str = "application/json";
        const TEXT: &str = "text/plain; charset=utf-8";
        use AnswerKind::{Accepted, BadSignature, Ignored, TryAgain};
        let (status, content_type, body) = match (self, kind) {
            (Self::Tripay(_), Accepted) => (200, JSON, r#"{"success":true}"#),
            (Self::Tripay(_), Ignored) => (200, JSON, r#"{"success":false,"message":"Unknown transaction"}"#),
            (Self::Tripay(_), BadSignature) => (200, JSON, r#"{"success":false,"message":"Invalid signature"}"#),
            // Sent again up to 3 times, 2 minutes apart.
            (Self::Tripay(_), TryAgain) => (200, JSON, r#"{"success":false,"message":"Try again later"}"#),
            (Self::Duitku(_), Accepted) => (200, TEXT, "OK"),
            (Self::Duitku(_), Ignored) => (200, TEXT, "Ignored"),
            (Self::Duitku(_), BadSignature) => (401, TEXT, "Invalid signature"),
            // Sent again up to 5 times, until the status is 200.
            (Self::Duitku(_), TryAgain) => (503, TEXT, "Try again later"),
            (Self::Oxapay(_), Accepted | Ignored) => (200, TEXT, "ok"),
            (Self::Oxapay(_), BadSignature) => (400, TEXT, "invalid signature"),
            (Self::Oxapay(_), TryAgain) => (500, TEXT, "try again later"),
        };
        CallbackAnswer { status, content_type, body }
    }
}

/// What the customer buys, as the provider shows it.
fn label(rupiah: i64) -> String {
    format!("Account credit {}", blance_money::text::rupiah(Micros::rupiah(rupiah)))
}

/// Unix seconds as providers write them. Nothing outside the years 2001 to 2100 is believed.
fn seconds(value: &Value) -> Option<Ms> {
    let seconds = number::whole(value).filter(|s| (1_000_000_000..4_102_444_800).contains(s))?;
    Some(Ms::new(seconds * 1_000))
}

/// Whole rupiah as a provider writes them. What no payment can be, for example nothing or a billion billions, is no amount:
/// it is never calculated with.
fn amount(value: &Value) -> Option<i64> {
    number::whole(value).filter(|whole| Micros::from_rupiah(*whole).is_ok())
}

/// A fee of the provider in rupiah, which may have a part behind the point.
fn fee(value: &Value) -> Option<Micros> {
    let micros = number::Decimal::read(value)?.of(1_000_000)?;
    (0..=1_000_000_000_000_000).contains(&micros).then(|| Micros::new(micros))
}

/// Only these fields of a message, in this order.
fn pick(from: &Value, fields: &[&str]) -> Value {
    let kept = fields.iter().filter_map(|name| Some(((*name).to_owned(), from.get(*name)?.clone())));
    Value::Object(kept.collect())
}

/// Whether a customer may be sent to this address of a provider. A page without TLS could be changed on its way to the
/// customer, so only the sandbox may have one (PAR-231).
fn is_safe_page(link: &str, mode: PayMode) -> bool {
    let url = url::Url::parse(link).ok().filter(|url| url.has_host() && link.len() <= 2_000);
    url.is_some_and(|url| url.scheme() == "https" || (url.scheme() == "http" && mode == PayMode::Sandbox))
}
