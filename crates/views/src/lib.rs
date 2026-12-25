//! Read-only questions that pages, the account API and the bot ask the database.
//!
//! Every function runs inside one [`Store::read`](blance_store::Store::read), so everything it says belongs to one moment.
//! It takes a [`Customer`](blance_accounts::Customer) or an [`Operator`](blance_accounts::Operator), never a bare id: who
//! may ask is decided before. What belongs to somebody else, was deleted or never existed is
//! [`StoreError::NotFound`](blance_store::StoreError::NotFound), one answer for all three.
//!
//! Fields that end in `_idr_micro` are micro-rupiah and those that end in `_idr` whole rupiah. Days are those of the
//! account's time zone; for operators they are those of Jakarta. Sentences come from the templates, apart from those of
//! the one list of codes.

mod account;
mod cursor;
mod days;
mod find;
mod floor;
mod home;
mod keys;
mod log;
mod names;
pub mod ops;
mod pace;
mod payments;
mod prices;
mod receipt;
mod requests;
mod short;
mod since;
mod sql;
mod statement;
mod usage;
mod used;

use blance_common::{Id, Usr};
use serde::Serialize;

pub use account::{AccountPage, account};
pub use cursor::{Cursor, Part};
pub use days::{Period, Span, date, day};
pub use find::{Found, FoundPage, find};
pub use floor::{floor, key_floor};
pub use home::{Frame, Home, Low, MoreKeys, Problem, Status, StatusWord, Steps, StripPart, frame, home};
pub use keys::{
    KeyCounts, KeyFilter, KeyOrder, KeyPage, KeyRow, Keys, ModelShare, Refusals, Step, Story, deleted_key, key, keys,
    tiles_in_use,
};
pub use log::{Cause, RefusedGroup, StateFilter};
pub use pace::Raise;
pub use payments::{Payment, payment, payments};
pub use prices::{Choice, Estimate, answers, answers_with, choice, estimate, estimate_with, models, shown_price};
pub use receipt::{Lowered, RefusedDetail, RequestDetail, RequestPage, receipt, request};
pub use requests::{
    Around, Bar, DayGroup, DaySum, Entry, RequestFilter, RequestLine, Requests, Totals, request_rows, requests,
};
pub use since::{changed_since, refused_since, status};
pub use statement::{Change, KeyPart, Statement, StatementLine, statement};
pub use usage::{GroupBy, usage};
pub use used::{KeyUse, KeysUsed, ModelPart, ModelUse, keys_used, models_used};

/// A customer, as a list names them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Who {
    pub id: Id<Usr>,
    pub name: String,
}
