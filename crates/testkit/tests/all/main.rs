//! The stand-ins themselves: every format, every signature, every scripted failure.

#![allow(clippy::unwrap_used, reason = "helper functions of tests are not seen as tests")]

#[cfg(feature = "browser")]
mod browser;
mod db;
mod full;
mod helpers;
mod model_answers;
mod model_checks;
mod model_play;
mod pay;
mod server;
mod smtp;
mod telegram;
mod turnstile;

use std::time::Duration;

const SOON: Duration = Duration::from_secs(10);
