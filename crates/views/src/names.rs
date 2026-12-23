//! Names and patterns of keys, deleted ones too: what they spent stays in every sum.

use std::collections::HashMap;

use blance_common::{KeyId, UserId};
use blance_shapes::FloorKey;
use blance_store::{Conn, StoreError};
use rusqlite::Row;

pub(crate) struct Names(HashMap<KeyId, FloorKey>);

impl Names {
    /// The names of these keys of a customer.
    pub fn read(c: &Conn, user: UserId, keys: impl Iterator<Item = KeyId>) -> Result<Self, StoreError> {
        let read = |r: &Row<'_>| Ok((r.get(3)?, FloorKey { id: r.get(0)?, name: r.get(1)?, tile: r.get(2)? }));
        // Nearly all of them are not deleted, and those lie together. A thousand questions would take longer.
        let sql = "SELECT public_id, name, tile, id FROM api_keys WHERE user_id = ?1 AND state <> 'deleted'";
        let mut names: HashMap<KeyId, FloorKey> =
            c.prepare_cached(sql)?.query_map([user], read)?.collect::<Result<_, _>>()?;
        let mut deleted = c.prepare_cached("SELECT public_id, name, tile, id FROM api_keys WHERE id = ?1")?;
        for key in keys {
            if !names.contains_key(&key) {
                names.extend([deleted.query_row([key], read)?]);
            }
        }
        Ok(Self(names))
    }

    pub fn one(key: KeyId, name: FloorKey) -> Self {
        Self(HashMap::from([(key, name)]))
    }

    pub fn of(&self, key: KeyId) -> Option<&FloorKey> {
        self.0.get(&key)
    }

    pub fn take(&mut self, key: KeyId) -> Option<FloorKey> {
        self.0.remove(&key)
    }

    pub fn all(self) -> Vec<FloorKey> {
        self.0.into_values().collect()
    }
}
