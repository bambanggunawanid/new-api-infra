//! `/app/money/{order}`: one payment, from the code to scan to the receipt (PAR-084, 085, 087 to 089).

use std::time::Duration;

use axum::extract::Path;
use blance_common::OrderId;
use blance_money::Micros;
use blance_money::text::rupiah;
use blance_pay::{Order, PayError};
use blance_shapes::OrderState;
use blance_ui::Section;
use serde::Serialize;

use super::methods::{Kind, Shown, way};
use super::words::{Words, steps, words};
use crate::base::{Answer, Console, Outcome, Sent, Who as _};
use crate::live::{self, View};

/// The data of `money/payment.html`.
#[derive(Serialize)]
struct Shows {
    order: Shown,
    steps: Vec<String>,
    words: Words,
    /// One tile of the drawing.
    unit: Micros,
    paid_idr: i64,
    credited_idr: i64,
    taken_idr: i64,
    kept_idr: i64,
    receipt: Option<Receipt>,
}

/// What a printed receipt says besides the facts.
#[derive(Serialize)]
struct Receipt {
    seller: String,
    seller_address: String,
    registration: String,
    buyer: String,
    buyer_email: Option<String>,
}

fn id(text: &str) -> Result<OrderId, Answer> {
    text.parse().map_err(|_| Answer::not_found())
}

fn refused(error: &PayError) -> Answer {
    match error {
        PayError::NotFound => Answer::not_found(),
        PayError::RateLimited(wait) => Answer::too_many(wait.as_secs()),
        error => Answer::broken(error),
    }
}

/// The page shows what is known. While a payment waits the provider is asked, and what it says within this time is there;
/// otherwise a live event brings it.
const PATIENCE: Duration = Duration::from_millis(1_500);

pub(super) async fn page(who: Console, Path(text): Path<String>) -> Outcome {
    let (id, live) = (id(&text)?, live::address(&who, View::Parts));
    let order = who.web().pay.look(who.customer(), id, PATIENCE).await.map_err(|error| refused(&error))?;
    let is_paid = matches!(order.state, OrderState::Credited | OrderState::Reversed);
    let receipt = if is_paid { Some(receipt(&who).await?) } else { None };
    let is_payable = order.is_open() && order.expires_at > who.web().store.now();
    let title = if is_payable { "Pay" } else { "Payment" };
    let shows = shows(&order, &who, receipt, is_payable);
    Ok(who.page(title).section(Section::Money).live(live).show("web/money/payment.html", shows).await)
}

pub(super) async fn cancel(Path(text): Path<String>, form: Sent<Console, ()>) -> Outcome {
    let (who, id) = (form.who, id(&text)?);
    match who.web().pay.cancel(who.customer(), id).await {
        Ok(order) => {
            let amount = rupiah(Micros::rupiah(order.rupiah));
            Ok(who.changed("/app/money", &format!("The payment of {amount} is cancelled."), order.id.as_str()))
        }
        Err(error @ (PayError::NotFound | PayError::RateLimited(_))) => Err(refused(&error)),
        // Paid in the meantime, for example: its own page tells.
        Err(error) => Ok(who.sorry(&format!("/app/money/{id}"), &error.to_string())),
    }
}

async fn receipt(who: &Console) -> Result<Receipt, Answer> {
    let account = who.web().accounts.account(who.customer()).await?;
    let seller = who.web().store.settings().operator.clone();
    let name = if account.display_name.is_empty() { &account.username } else { &account.display_name };
    Ok(Receipt {
        seller: seller.company,
        seller_address: seller.address,
        registration: seller.registration,
        buyer: name.clone(),
        buyer_email: account.email.map(|email| email.expose().clone()),
    })
}

fn shows(order: &Order, who: &Console, receipt: Option<Receipt>, is_payable: bool) -> Shows {
    let way = way(order.method, order.channel.as_deref());
    let brand = &who.web().store.settings().brand.name;
    let is_paid = matches!(order.state, OrderState::Credited | OrderState::Reversed);
    Shows {
        steps: if is_payable { steps(&way, order.rupiah, brand) } else { Vec::new() },
        words: words(order, &who.customer().zone, is_payable),
        unit: unit(order.rupiah),
        paid_idr: order.arrived().unwrap_or(if is_paid { order.rupiah } else { 0 }),
        credited_idr: order.credited.whole_rupiah(),
        taken_idr: order.taken_back.whole_rupiah(),
        kept_idr: order.left().whole_rupiah(),
        receipt,
        order: Shown {
            id: order.id.to_string(),
            state: order.state,
            partly: order.state == OrderState::Reversed && order.left().is_positive(),
            is_over: order.is_open() && !is_payable,
            amount_idr: order.rupiah,
            credited_idr: order.credited.whole_rupiah(),
            method: way.name,
            short_method: way.short,
            started_at: order.created_at,
            expires_at: order.expires_at,
            credited_at: order.credited_at,
            qr_text: order.qr_text.clone().filter(|_| is_payable),
            // What a wallet calls its number means nothing to people: its page shows how to pay.
            pay_code: order.pay_code.clone().filter(|_| is_payable && !matches!(way.kind, Kind::Wallet | Kind::Phone)),
            checkout_url: order.checkout_url().filter(|_| is_payable).map(str::to_owned),
        },
    }
}

/// The smallest round amount of which at most a hundred make the whole. It begins at Rp 1.000, so that Rp 50.000 looks half
/// as large as Rp 100.000.
fn unit(rupiah: i64) -> Micros {
    let steps = [1_000, 2_000, 5_000, 10_000, 20_000];
    Micros::rupiah(steps.into_iter().find(|step| rupiah / step <= 100).unwrap_or(50_000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_payment_is_drawn_with_at_most_a_hundred_tiles() {
        for (rupiah, step) in
            [(20_000, 1_000), (50_000, 1_000), (100_000, 1_000), (250_000, 5_000), (5_000_000, 50_000)]
        {
            assert_eq!(unit(rupiah), Micros::rupiah(step));
        }
    }
}
