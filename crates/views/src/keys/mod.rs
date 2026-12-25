//! Keys: the list in the order of what needs somebody, and one key with everything about it (PAR-041, 045 to 062).

mod list;
mod one;
mod row;
mod story;

use blance_accounts::Customer;
use blance_common::{Id, Key, KeyId};
use blance_shapes::KeyState;
use blance_store::{Conn, StoreError};
use rusqlite::OptionalExtension as _;

pub use list::{KeyCounts, KeyFilter, KeyOrder, Keys, keys, tiles_in_use};
pub use one::{KeyPage, ModelShare, deleted_key, key};
pub(crate) use one::{by_model, models_of, newest};
pub use row::KeyRow;
pub(crate) use row::{load, load_one, load_with};
pub(crate) use story::story;
pub use story::{Refusals, Step, Story};

/// Whether requests are refused until somebody does something: at its cap, or stopped by us (PAR-005).
pub(crate) const fn is_stopped(state: KeyState) -> bool {
    matches!(state, KeyState::AtCap | KeyState::Blocked)
}

/// The row of a key of this customer that is not deleted.
pub(crate) fn row_of(c: &Conn, who: &Customer, key: Id<Key>) -> Result<KeyId, StoreError> {
    c.prepare_cached("SELECT id FROM api_keys WHERE public_id = ?1 AND user_id = ?2 AND state <> 'deleted'")?
        .query_row((key, who.user), |r| r.get(0))
        .optional()?
        .ok_or(StoreError::NotFound("the key"))
}
