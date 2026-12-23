//! Money in this product.
//!
//! * Every amount is a whole number of **micro-rupiah** ([`Micros`]): 1 Rp = 1 000 000.
//! * Every token price is a whole number of **rupiah per 1 000 000 tokens**, which is the same number as
//!   micro-rupiah per token. So `cost = tokens × price` is exact. There is no rounding and no floating point
//!   in this crate; rounding happens only in [`text`], when an amount is shown to a person.
//! * Nothing here reads a clock, a file or the network.

mod amount;
mod grant;
mod price;
pub mod text;

pub use amount::{AmountError, MAX_AMOUNT, MICROS_PER_RUPIAH, Micros};
pub use grant::{Ask, Grant, KEEP, grant};
pub use price::{CacheAsk, LongRates, Price, Rates, Usage};
