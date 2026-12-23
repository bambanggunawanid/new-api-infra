//! The store from the outside: a real file in a temporary folder, the real threads.
//!
//! Tests about money carry the section of 10-money.md in their name; the others the rule or chapter they prove.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "helpers of tests may stop them")]

mod batches;
mod clock;
mod closing;
mod common;
mod crashes;
mod gate;
mod log;
mod measure;
mod model;
mod money_3_2;
mod money_3_3;
mod money_3_4;
mod money_3_5;
mod opening;
mod processes;
mod recorder;
mod retention;
mod servers;
mod snapshots;
mod tables;
mod worker;
mod writer;
