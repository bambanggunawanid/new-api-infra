//! The common ground of every page: who looks, which form was sent, how to answer.
//!
//! ```text
//! request ─► front: Network, session, cookies ─► extractor: Console │ SignedIn │ SignedOut │ Anybody │ Sent<…>
//!                                                        │
//!            cookies, headers, request id ◄── Answer ◄── handler
//! ```
//!
//! * [`Pages`] is the list of addresses. A form can only be added with a handler that takes [`Sent`] or [`SentByScript`]
//!   as its last argument, and those have checked where the form comes from and its token before the handler runs.
//! * [`Console`] is a customer with everything the console needs. [`SignedIn`] may still miss an address or answers;
//!   [`SignedOut`] has no session; [`Anybody`] is whoever holds the browser.
//! * [`Shell`] shows a template with the frame around it. [`Front::go`], [`Front::done`] and [`Front::sorry`] send
//!   somebody on, with one message.
//! * [`Broken`] keeps a page alive when one of its regions cannot be read.

mod answer;
mod flash;
mod form;
mod front;
mod limits;
mod pages;
mod shell;
mod web;
mod who;

pub use answer::{Answer, Outcome};
pub use form::{Sent, SentByScript, TakesForm, amount, many, ticked};
pub use front::Front;
pub(crate) use front::with_return;
pub use limits::Limit;
pub use pages::Pages;
pub use shell::{Broken, F, Shell};
pub use web::{Config, Deps, Web};
pub use who::{Anybody, Console, Proof, SignedIn, SignedOut, Who};
