//! The three payment providers, with the formats, signatures and habits of the real ones.
//!
//! All three work alike: the code under test creates a payment at [`Till::base_url`]; the test moves it with
//! [`Till::set`] and sends as many callbacks as it likes, right or wrong, with [`Till::callback`].

mod callback;
mod checkout;
mod deal;
mod duitku;
mod oxapay;
pub mod sign;
mod till;
mod tripay;

pub use callback::{Callback, Reply};
pub use deal::{Deal, PayState};
pub use duitku::MockDuitku;
pub use oxapay::MockOxapay;
pub use till::{Operation, Till};
pub use tripay::MockTripay;
