//! Payments with a real database and stand-ins for the providers.
#![allow(clippy::unwrap_used, clippy::panic, reason = "helper functions of tests are not seen as tests")]

mod codes;
mod common;
mod crash;
mod credit;
mod crypto;
mod decide;
mod limits;
mod lost;
mod options;
mod poll;
mod races;
mod random;
mod reconcile;
mod refused;
mod reverse;
mod start;
mod unknown;
