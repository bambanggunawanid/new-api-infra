//! End-to-end tests: the finished programs as their own processes, and stand-ins for everything outside.
//!
//! ```text
//! browser, SDK, visitor ──► edge (does what nginx does) ──► blance-server ──► stand-ins of blance-testkit
//!                                                             │ database, journal, settings in a temporary folder
//!                                      test ──► TestDb ───────┘ the same database, for seeds and for looking
//! ```
//!
//! `cargo xtask e2e` builds the programs, says where they are in `BLANCE_BIN_DIR` and runs `crates/e2e/tests`. Without it the
//! tests end with that sentence: programs older than their sources prove nothing.
//!
//! ```no_run
//! # async fn demo() {
//! use blance_e2e::Stack;
//!
//! let stack = Stack::start().await;
//! let rina = stack.customer("rina").await;
//! let mut visitor = stack.visitor();
//! visitor.sign_in(&rina).await;
//! assert_eq!(visitor.get("/device").await.status, 200);
//! stack.advance(std::time::Duration::from_secs(3600)).await;
//! # }
//! ```
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    clippy::print_stderr,
    reason = "this crate runs only inside tests: when it cannot do its work, the test must end with the reason"
)]

mod bot;
mod caller;
mod desk;
mod edge;
mod office;
mod outside;
mod people;
mod programs;
mod stack;
mod tap;
mod things;
mod visitor;

pub use bot::{Bot, OPERATORS};
pub use caller::{Caller, PATIENCE, Row, Told, chat, id_of, messages, read_until, responses, streamed, with};
pub use desk::Desk;
pub use edge::Edge;
pub use office::{ACTIONS, Action, Address, Before, May, Scene, addresses_of};
pub use outside::Outside;
pub use people::{OPERATOR_PASSWORD, PASSWORD, Person, customer_in};
pub use programs::{Output, Program};
pub use stack::{Plan, Slot, Stack};
pub use tap::{Exchange, Tap};
pub use things::Door;
pub use visitor::{Got, Visitor};
