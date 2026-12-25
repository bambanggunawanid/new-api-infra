//! Money through the finished server: nothing is spent twice, nothing falls below zero, and no hold is ever left over, also
//! with two servers, over midnight and after `kill -9` (E05 to E11).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test ends with the reason")]

mod caps;
mod crash;
mod credit;
mod prices;
mod servers;

use blance_e2e::Stack;
use blance_money::Micros;
use blance_testkit::TestKey;

const RP: fn(i64) -> Micros = Micros::rupiah;

const MESSAGES: &str = "/v1/messages";

/// A customer with this much credit and a key with this cap, in rupiah.
async fn somebody(stack: &Stack, name: &str, credit: i64, cap: i64) -> TestKey {
    let person = stack.customer_with_credit(name, credit).await;
    stack.db.key_with(&person.buyer, |key| key.cap = RP(cap)).await
}
