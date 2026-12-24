//! The questions against a real database: the account of the designs, a large service, and small cases of their own.

#![allow(clippy::unwrap_used, clippy::panic, reason = "helper functions of tests are not seen as tests")]

mod cases;
mod credit;
mod designs;
mod floors;
mod keys;
mod large;
mod operators;
mod raw;
mod receipts;
mod shop;
mod speed;
mod thousand;
mod world;

use blance_money::{Micros, text};

const RP: fn(i64) -> Micros = Micros::rupiah;

/// An amount as people see it, with a plain space.
fn shown(amount: Micros) -> String {
    text::rupiah(amount).replace('\u{a0}', " ")
}

fn exact(amount: Micros) -> String {
    text::rupiah_exact(amount).replace('\u{a0}', " ")
}
