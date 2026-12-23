//! The pages as people meet them: the real router on a real database, with stand-ins for everything outside.
#![allow(clippy::unwrap_used, clippy::panic, reason = "helper functions of tests are not seen as tests")]

mod auth;
mod base;
mod home;
mod keys;
mod live;
mod look_a;
mod requests;
mod stage;
