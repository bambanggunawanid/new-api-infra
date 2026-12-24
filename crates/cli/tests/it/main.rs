//! The commands against a stand-in for our server, with a home folder, a clock, a keychain and a browser of their own.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test ends where something is wrong")]

#[path = "../../../client/tests/common/mod.rs"]
mod common;

mod account;
mod all_day;
mod ask;
mod at_a_terminal;
mod chat;
mod house;
mod keys;
mod look;
mod other;
mod photo;
mod room;
mod setup;
mod sign_in;
mod speed;
mod terminal;
mod update;
