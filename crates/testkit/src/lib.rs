//! Stand-ins for the outside world and a ready database, for tests.
//!
//! Every stand-in is a small server on a free port of 127.0.0.1. It starts with one call, stops when it is dropped,
//! and remembers what it received ([`Server::seen`]). They are as strict as the real services: a request that the real
//! one would refuse is refused here too.
//!
//! ```no_run
//! # async fn demo() {
//! use blance_testkit::{Answer, MockModel};
//!
//! let model = MockModel::start().await;
//! model.next(Answer::text("Halo dunia"));
//! // … let the code under test talk to `model.url()` with the key `model.key()` …
//! assert_eq!(model.seen().len(), 1);
//! # }
//! ```
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "this crate runs only inside tests: when a stand-in cannot do its work, the test must end with the reason"
)]

mod authenticator;
mod breach;
#[cfg(feature = "browser")]
mod browser;
mod db;
mod json;
#[allow(clippy::result_large_err, reason = "an error is made once per request of a test")]
mod model;
mod net;
pub mod pay;
pub mod recorded;
mod smtp;
mod telegram;
mod turnstile;
mod wait;

pub use authenticator::authenticator_code;
pub use blance_common::TestClock;
pub use breach::MockBreachList;
#[cfg(feature = "browser")]
pub use browser::{Browser, Look, Page, Problem, chromium};
pub use db::{
    Buyer, Large, NewCustomer, NewModel, NewOrder, NewProvider, NewRefusals, Played, Sample, Staff, TestDb, TestKey,
    TestModel, TestProvider,
};
pub use json::{as_set, assert_json, assert_json_includes, json_differences};
pub use model::{
    Answer, ApiError, Ask, Block, Endpoint, Flavour, Iteration, MockModel, MockModelBuilder, OWNER_HEADERS, Stop,
    ThinkingBlock,
};
pub use net::{Call, Chunks, End, Fault, Gate, Port, Server, TestCa, free_port, plain_client, serve};
pub use pay::{MockDuitku, MockOxapay, MockTripay};
pub use smtp::{Mail, MockSmtp, SmtpStage, SmtpTls, SmtpTrouble};
pub use telegram::{MockTelegram, TelegramBot, TelegramCall, TelegramTrouble};
pub use turnstile::MockTurnstile;
pub use wait::{Check, eventually};
