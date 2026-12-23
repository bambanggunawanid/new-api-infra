//! "Needs you": what stopped, what waits, each with its repair.

use blance_common::{Ms, Zone};
use blance_shapes::OrderState;
use blance_store::names::PayMethod;
use blance_views::{Payment, Problem};
use serde::Serialize;

use crate::keys::{KeyView, RaiseChoice, raises};

/// One entry for `needs.problem`. The template asks which of key, order and raise there are.
#[derive(Clone, Debug, Default, Serialize)]
pub(super) struct Need {
    pub is: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    key: Option<KeyView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    order: Option<Order>,
    #[serde(skip_serializing_if = "Option::is_none")]
    raise: Option<Vec<RaiseChoice>>,
    stopped_at: Option<Ms>,
    refused: u64,
    reaches_on: Option<String>,
    pace_idr_micro: blance_money::Micros,
    model: Option<String>,
    since: Option<Ms>,
    says: Option<String>,
    /// `2026-12-31`
    at: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
struct Order {
    id: blance_common::OrderId,
    state: OrderState,
    amount_idr: i64,
    method: String,
    expires_at: Ms,
}

impl Need {
    pub fn new(problem: Problem, zone: &Zone) -> Self {
        let of_key = |is, row: Box<blance_views::KeyRow>, raise: Option<Vec<blance_views::Raise>>| {
            let raise = raise.map(|raise| raises(&raise, row.key.cap_period));
            let (key, too_early) = (KeyView::new(*row.clone(), zone), row.too_early);
            Self {
                is,
                stopped_at: key.stopped_at,
                refused: key.refused,
                reaches_on: row.reaches_on.filter(|_| !too_early).map(|at| blance_views::date(zone, at)),
                pace_idr_micro: row.pace_idr_micro,
                key: Some(key),
                raise,
                ..Self::default()
            }
        };
        let of_order = |is, order: Box<Payment>| Self { is, order: Some(Order::new(&order)), ..Self::default() };
        let date = |at| Some(blance_views::date(zone, at));
        match problem {
            Problem::KeyBlocked { key } => of_key("key_blocked", key, None),
            Problem::KeyAtCap { key, raise } => of_key("key_at_cap", key, Some(raise)),
            Problem::KeyNearCap { key, raise } => of_key("key_near_cap", key, Some(raise)),
            Problem::PaymentWaiting { order } => of_order("payment_waiting", order),
            Problem::PaymentChecked { order } => of_order("payment_checked", order),
            Problem::PaymentFailed { order } => of_order("payment_failed", order),
            Problem::NoEmail => Self { is: "no_email", ..Self::default() },
            Problem::ModelDown { model, since, says } => {
                Self { is: "model_down", model: Some(model), since: Some(since), says, ..Self::default() }
            }
            Problem::ModelRetires { model, at } => {
                Self { is: "model_retires", model: Some(model), at: date(at), ..Self::default() }
            }
            Problem::ModelRetired { model, at } => {
                Self { is: "model_retired", model: Some(model), at: date(at), ..Self::default() }
            }
        }
    }
}

impl Order {
    fn new(order: &Payment) -> Self {
        Self {
            id: order.id,
            state: order.state,
            amount_idr: order.amount_idr,
            method: method(order.method, order.channel.as_deref()).to_owned(),
            expires_at: order.expires_at,
        }
    }
}

/// A way to pay, as people say it.
fn method(method: PayMethod, channel: Option<&str>) -> &'static str {
    const CHANNELS: [(&str, &str); 11] = [
        ("QRIS", "QRIS"),
        ("QRIS2", "QRIS"),
        ("QRISC", "QRIS"),
        ("BCAVA", "BCA virtual account"),
        ("MANDIRIVA", "Mandiri virtual account"),
        ("BNIVA", "BNI virtual account"),
        ("BRIVA", "BRI virtual account"),
        ("PERMATAVA", "Permata virtual account"),
        ("OVO", "OVO"),
        ("DANA", "DANA"),
        ("SHOPEEPAY", "ShopeePay"),
    ];
    let known = channel.and_then(|code| CHANNELS.iter().find(|known| known.0 == code));
    match (method, known) {
        (PayMethod::Crypto, _) => "Crypto",
        (_, Some((_, name))) => name,
        _ => "Bank transfer, e-wallet or QRIS",
    }
}
