use std::fmt;
use std::sync::Arc;

use serde_json::Value;

/// How a payment stands at the provider. A provider that lacks a state shows the nearest one it has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayState {
    /// Created, nothing paid yet.
    Waiting,
    /// OxaPay: the money is on its way.
    Paying,
    /// Paid in full.
    Paid,
    /// OxaPay: less than the invoice arrived.
    Underpaid,
    /// OxaPay: the merchant accepted it by hand.
    ManuallyAccepted,
    /// The time is over.
    Expired,
    /// It did not go through.
    Failed,
    /// OxaPay: on its way back.
    Refunding,
    /// Paid back.
    Refunded,
}

pub(crate) type Change = Arc<dyn Fn(&mut Value) + Send + Sync>;

/// A payment as the provider knows it.
#[derive(Clone)]
pub struct Deal {
    /// Our order number.
    pub order: String,
    /// The provider's own number.
    pub reference: String,
    /// Rupiah.
    pub amount: i64,
    /// Where it stands.
    pub state: PayState,
    /// The channel; empty where the provider lets the customer choose.
    pub method: String,
    /// Where callbacks go.
    pub callback_url: String,
    /// Where the customer returns to.
    pub return_url: String,
    /// Unix seconds.
    pub created_at: i64,
    /// Unix seconds.
    pub expires_at: i64,
    /// Unix seconds.
    pub paid_at: Option<i64>,
    /// Duitku: the version of the signature that was used to create it.
    pub signature_version: u8,
    /// OxaPay: what arrived, in ten-thousandths of the invoice. 10,000 is exactly the invoice.
    pub received: i64,
    /// The create request as it was sent.
    pub request: Value,
    pub(crate) reads_as: Option<Change>,
}

impl fmt::Debug for Deal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Deal({}, {}, Rp {}, {:?})", self.order, self.reference, self.amount, self.state)
    }
}

impl Deal {
    /// Applies what the test ordered for answers about this payment.
    pub(crate) fn as_read(&self, mut view: Value) -> Value {
        if let Some(change) = &self.reads_as {
            change(&mut view);
        }
        view
    }
}

/// A text field of a request; empty when it is missing.
pub(crate) fn text(body: &Value, field: &str) -> String {
    body[field].as_str().unwrap_or_default().to_owned()
}
