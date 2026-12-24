//! What a payment says about itself (PAR-087, PAR-088): what happened, what happened to the money, what to do.

use blance_common::{Zone, month_name};
use blance_money::Micros;
use blance_money::text::rupiah;
use blance_pay::{Failure, Order};
use blance_shapes::OrderState;
use serde::Serialize;

use super::methods::{Kind, Way};

#[derive(Default, Serialize)]
pub(super) struct Words {
    head: String,
    says: String,
}

/// The headline and one or two sentences. Empty while it can be paid: then the page says how.
pub(super) fn words(order: &Order, zone: &Zone, is_payable: bool) -> Words {
    let amount = rupiah(Micros::rupiah(order.rupiah));
    let made = |head: String, says: String| Words { head, says };
    match order.state {
        OrderState::Created | OrderState::Pending if is_payable => Words::default(),
        OrderState::Created | OrderState::Pending => made(
            "The time to pay ran out.".to_owned(),
            "If you have paid, we are checking: the credit is added as soon as the money reaches us, also later. If you \
             have not, nothing was charged."
                .to_owned(),
        ),
        OrderState::Credited => {
            let when = order.credited_at.map(|at| {
                let at = zone.civil(at);
                let month = month_name(at.month).get(..3).unwrap_or_default();
                format!(" on {}\u{a0}{month} at {:02}:{:02}", at.day, at.hour, at.minute)
            });
            let (when, came) = (when.unwrap_or_default(), order.arrived().unwrap_or(order.rupiah));
            let credited = if order.credited == Micros::rupiah(came) {
                "all of it became credit".to_owned()
            } else {
                format!("{} of it became credit", rupiah(order.credited))
            };
            let says = if came == order.rupiah {
                format!("The money arrived{when} and {credited}.")
            } else {
                format!("{} of {amount} arrived{when}, and {credited}.", rupiah(Micros::rupiah(came)))
            };
            made(format!("{} is in your balance.", rupiah(order.credited)), says)
        }
        OrderState::Expired => made(
            "The time to pay ran out.".to_owned(),
            "Nothing was charged. If you paid after that, the credit is still added when the payment reaches us."
                .to_owned(),
        ),
        OrderState::Cancelled => made(
            "You cancelled this payment.".to_owned(),
            "Nothing was charged. If you paid it all the same, the credit is still added when the payment reaches us."
                .to_owned(),
        ),
        OrderState::Failed if order.failure() == Some(Failure::NotStarted) => made(
            "This payment could not be started.".to_owned(),
            "The payment company did not take it. Nothing was charged.".to_owned(),
        ),
        OrderState::Failed => made(
            "This payment did not go through.".to_owned(),
            "The payment company says that it failed, so no credit was added. If the money left your account all the \
             same, write to us with the payment number."
                .to_owned(),
        ),
        OrderState::NeedsReview => {
            let arrived = match order.arrived() {
                Some(arrived) if arrived < order.rupiah => {
                    format!("Only {} arrived for this payment.", rupiah(Micros::rupiah(arrived)))
                }
                _ => "This payment needs a look before the credit is added.".to_owned(),
            };
            let says = format!("{arrived} We check it by hand, usually on the same working day. You do not have to pay again.");
            made(format!("{amount} is being checked."), says)
        }
        OrderState::Closed => made(
            "This payment was closed without credit.".to_owned(),
            "We checked it and added nothing for it. If you think that is wrong, write to us with the payment number."
                .to_owned(),
        ),
        OrderState::Reversed => {
            let kept = order.left();
            let says = if kept.is_positive() {
                format!(
                    "That part of the payment went back or was withdrawn, so its credit is gone. {} stays yours.",
                    rupiah(kept)
                )
            } else {
                "The payment went back or was withdrawn, so its credit is gone.".to_owned()
            };
            made(format!("{} was taken back.", rupiah(order.taken_back)), says)
        }
    }
}

/// How to pay, step by step.
pub(super) fn steps(way: &Way, amount: i64, brand: &str) -> Vec<String> {
    let amount = rupiah(Micros::rupiah(amount));
    let steps: [String; 3] = match way.kind {
        Kind::Scan => [
            "Open your bank or e-wallet app and choose QRIS.".to_owned(),
            "Scan the code. On this phone: take a screenshot and open it in the app.".to_owned(),
            format!("Check the amount, {amount}, and confirm."),
        ],
        Kind::Account => [
            "Open your bank app, or go to an ATM, and choose virtual account.".to_owned(),
            format!("Enter the number and check that the name is {brand}."),
            format!("Pay exactly {amount}."),
        ],
        Kind::Phone => [
            format!("Open {} on the phone with the number you gave.", way.short),
            format!("Open the request to pay {amount}."),
            "Confirm it before the time runs out.".to_owned(),
        ],
        Kind::Wallet => [
            format!("Open the payment page and continue to {}.", way.short),
            format!("Check the amount, {amount}, and confirm."),
            "Come back here.".to_owned(),
        ],
        Kind::Page => [
            "Open the payment page and choose a bank, a wallet or QRIS.".to_owned(),
            format!("Pay exactly {amount}."),
            "Come back here.".to_owned(),
        ],
        Kind::Crypto => [
            "Open the payment page and choose USDT or USDC and a network.".to_owned(),
            "Send the exact amount shown there, over that network, in one payment.".to_owned(),
            "Come back here. The network needs some minutes to confirm.".to_owned(),
        ],
    };
    steps.into()
}
