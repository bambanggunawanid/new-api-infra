//! The account API, sign-in for programs and the bot's door, behind real ports and on a real database.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test ends where something is wrong")]

mod account;
mod bot;
mod bot_chat;
mod bot_notices;
mod doors;
mod keys;
mod limits;
mod live;
mod lost;
mod oauth;
mod strange;
mod world;
