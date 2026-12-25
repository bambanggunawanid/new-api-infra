use blance_common::{Id, Key as KeyRef, Ms, OrderId, Req};
use blance_money::Micros;
use serde::{Deserialize, Serialize};

use crate::{Balance, Key, RequestRow};

/// The state of a payment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderState {
    Created,
    Pending,
    Credited,
    Failed,
    Expired,
    Cancelled,
    NeedsReview,
    Closed,
    Reversed,
}

impl OrderState {
    pub const ALL: [Self; 9] = [
        Self::Created,
        Self::Pending,
        Self::Credited,
        Self::Failed,
        Self::Expired,
        Self::Cancelled,
        Self::NeedsReview,
        Self::Closed,
        Self::Reversed,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Pending => "pending",
            Self::Credited => "credited",
            Self::Failed => "failed",
            Self::Expired => "expired",
            Self::Cancelled => "cancelled",
            Self::NeedsReview => "needs_review",
            Self::Closed => "closed",
            Self::Reversed => "reversed",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.as_str() == text)
    }
}

/// Something that just happened in an account. Sent on `GET /api/v1/live` as `event: <name>` with the fields as `data`;
/// the pages receive the same events with ready-made HTML.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Live {
    /// A request was accepted and its worst case is held.
    Admitted {
        request: RequestRow,
    },
    /// The model began to answer. The hold may have been adjusted to the real input.
    FirstByte {
        request_id: Id<Req>,
        at: Ms,
        input_tokens: Option<u64>,
        held_idr_micro: Micros,
    },
    /// At most once a second, only while somebody listens. Counted by us, so estimated.
    Progress {
        request_id: Id<Req>,
        output_tokens: u64,
        cost_idr_micro: Micros,
    },
    /// The request ended and its real cost is known.
    Settled {
        request: RequestRow,
    },
    /// A request was refused before it began. Not charged.
    Refused {
        request_id: Id<Req>,
        key_id: Id<KeyRef>,
        at: Ms,
        code: String,
        model: String,
    },
    /// A key was made, changed, stopped or is running again.
    KeyState {
        key: Key,
    },
    /// A key is gone.
    KeyDeleted {
        key_id: Id<KeyRef>,
    },
    Balance {
        balance: Balance,
    },
    PaymentState {
        order_id: OrderId,
        state: OrderState,
        amount_idr: i64,
    },
    /// Events were missed, or this server is about to stop: load everything again.
    Resync,
}

impl Live {
    /// The name in the `event:` line.
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Admitted { .. } => "admitted",
            Self::FirstByte { .. } => "first_byte",
            Self::Progress { .. } => "progress",
            Self::Settled { .. } => "settled",
            Self::Refused { .. } => "refused",
            Self::KeyState { .. } => "key_state",
            Self::KeyDeleted { .. } => "key_deleted",
            Self::Balance { .. } => "balance",
            Self::PaymentState { .. } => "payment_state",
            Self::Resync => "resync",
        }
    }
}
