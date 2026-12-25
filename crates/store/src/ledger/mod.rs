//! All money: balances, caps, reservations, settlements, credit (10-money.md).
//!
//! Only this module writes `wallets`, `holds`, `ledger`, `usage_hours` and the money columns of `api_keys` and
//! `requests`. Every function takes the open transaction, so a payment, a code or an operator's action and its credit are
//! always one commit. The section numbers in the comments are those of the contract.

pub mod check;
pub(crate) mod key;
mod lost;
mod notices;
mod period;
mod post;
mod reserve;
mod resize;
mod settle;
mod wallet;

pub use check::{Violation, check};
pub use key::{AddKey, KeyMoney, add_key, close_key, key_money, set_cap};
pub use lost::{open_holds, release_forgotten, release_lost};
pub use post::{Credit, CreditFrom, Debit, DebitFor, LedgerError, Posted, credit, debit};
pub use reserve::{Admission, Refusal, Reserve, Reserved, Short, can_start, reserve, worst_case};
pub use resize::{Resized, is_worth_resizing, resize};
pub use settle::{Bill, Ending, Outcome, Settle, Settled, settle};
pub(crate) use wallet::relax_strict;
pub use wallet::{Wallet, open_wallet, set_low_level, set_strict, wallet};
