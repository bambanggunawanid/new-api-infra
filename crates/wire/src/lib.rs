//! The model makers' formats. No I/O: bytes and facts go in, bytes and facts come out.
//!
//! A request passes [`scan`], which refuses what cannot be sold and measures the rest, then [`splice`], which changes a
//! few ranges, or [`convert`], when the model speaks the other family's format. The answer passes the [`tap`], which
//! reads the numbers, or a converter that has a tap inside. [`ending`] says what is charged.

#![warn(missing_docs)]

pub mod bound;
mod chat_stream;
pub mod convert;
mod dialect;
pub mod ending;
pub mod error;
mod json;
pub mod models;
pub mod scan;
pub mod splice;
pub mod sse;
pub mod tap;
pub mod usage;

pub use chat_stream::HideUsage;
pub use dialect::{Dialect, Endpoint};
pub use json::{Kind, Span};
