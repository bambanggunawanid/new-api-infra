//! Real attacks on the finished programs: by a visitor, a customer, a thief with a stolen token, staff, and a program in a
//! neighbouring container (35-security.md, accounts.md 16; E03, E30, E44).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test ends with the reason")]

mod cast;
mod neighbours;
mod secrets;
mod sessions;
mod staff;
mod strangers;
mod thieves;
mod typing;
mod visitors;
