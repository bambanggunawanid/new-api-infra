//! "Needs you": what stopped, what waits, each with its repair.

use blance_common::{Ms, Zone};
use blance_money::text::plural;
use blance_shapes::{KeyState, OrderState};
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

/// The line about stopped keys above the floor of a phone, where the list "Needs you" is far below (51-design.md 2).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(super) struct Alert {
    words: String,
    by_us: bool,
    href: String,
    link: &'static str,
}

impl Alert {
    /// `stopped`: how many keys take no requests, those that the list has no room for included.
    pub fn of(needs: &[Need], stopped: usize, support: &str) -> Option<Self> {
        let is_stop = |need: &&Need| matches!(need.is, "key_blocked" | "key_at_cap");
        let first = needs.iter().find(is_stop)?;
        let by_us = first.is == "key_blocked";
        if stopped > 1 {
            let words = format!("{} have stopped.", plural(u64::try_from(stopped).unwrap_or(u64::MAX), "key", "keys"));
            return Some(Self { words, by_us, href: "#needs".to_owned(), link: "See them" });
        }
        let name = &first.key.as_ref()?.key.name;
        let place = needs.iter().position(|need| need.is == first.is).unwrap_or(0) + 1;
        Some(if by_us {
            let href = format!("mailto:{support}");
            Self { words: format!("{name} was stopped by us."), by_us, href, link: "Contact support" }
        } else {
            Self { words: format!("{name} has stopped."), by_us, href: format!("#need-{place}"), link: "Raise its cap" }
        })
    }
}

/// Keys that need somebody and have no entry of their own, as one line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(super) struct More {
    count: usize,
    words: String,
    href: String,
}

impl More {
    pub fn new(of: blance_views::MoreKeys) -> Self {
        let says = |one: &str, many: &str, state: &str| {
            let words =
                if of.count == 1 { format!("1 more key {one}") } else { format!("{} more keys {many}", of.count) };
            Self { count: of.count, words, href: format!("/app/keys{state}") }
        };
        match of.state {
            Some(KeyState::Blocked) => says("was stopped by us", "were stopped by us", "?state=blocked"),
            Some(KeyState::AtCap) => says("has stopped", "have stopped", "?state=at_cap"),
            Some(KeyState::NearCap) => says("is near its cap", "are near their cap", "?state=near_cap"),
            _ => says("needs you", "need you", ""),
        }
    }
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
            method: crate::money::way_name(order.method, order.channel.as_deref()),
            expires_at: order.expires_at,
        }
    }
}
