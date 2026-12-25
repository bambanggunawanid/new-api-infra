//! Small helpers for queries whose conditions depend on a filter.

use blance_common::{Id, KeyId, ModelId, Ms, Prefix, ProviderId, UserId};
use blance_money::Micros;
use rusqlite::Row;
use rusqlite::types::Value;

/// What can stand for a `?` of a [`Where`].
pub(crate) trait Bound {
    fn bound(self) -> Value;
}

macro_rules! bound {
    ($($type:ty: |$value:ident| $made:expr;)*) => {$(
        impl Bound for $type {
            fn bound(self) -> Value {
                let $value = self;
                $made
            }
        }
    )*};
}

bound! {
    i64: |n| Value::Integer(n);
    usize: |n| Value::Integer(i64::try_from(n).unwrap_or(i64::MAX));
    Ms: |at| Value::Integer(at.get());
    UserId: |id| Value::Integer(id.0);
    KeyId: |id| Value::Integer(id.0);
    ModelId: |id| Value::Integer(id.0);
    ProviderId: |id| Value::Integer(id.0);
    &String: |text| Value::Text(text.clone());
    &str: |text| Value::Text(text.to_owned());
}

impl<K: Prefix> Bound for Id<K> {
    fn bound(self) -> Value {
        Value::Text(self.to_string())
    }
}

/// The conditions of a query with their values, in order. The texts are ours, only the values come from people.
#[derive(Clone, Debug, Default)]
pub(crate) struct Where {
    text: String,
    values: Vec<Value>,
}

impl Where {
    /// Adds a condition with one `?`.
    pub fn and(&mut self, condition: &str, value: impl Bound) -> &mut Self {
        self.fixed(condition).add(value)
    }

    /// Adds a value for a `?` that stands after the conditions, or for the second one in the last condition.
    pub fn add(&mut self, value: impl Bound) -> &mut Self {
        self.values.push(value.bound());
        self
    }

    /// Adds a condition when there is a value for it.
    pub fn maybe(&mut self, condition: &str, value: Option<impl Bound>) -> &mut Self {
        if let Some(value) = value {
            self.and(condition, value);
        }
        self
    }

    /// Adds a condition without a value.
    pub fn fixed(&mut self, condition: &str) -> &mut Self {
        self.text.push_str(if self.text.is_empty() { "WHERE " } else { " AND " });
        self.text.push_str(condition);
        self
    }

    /// `WHERE …`, or nothing.
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn values(&self) -> &[Value] {
        &self.values
    }
}

/// A column with a count or a sum of counts.
pub(crate) fn count(row: &Row<'_>, column: usize) -> rusqlite::Result<u64> {
    Ok(u64::try_from(row.get::<_, Option<i64>>(column)?.unwrap_or(0)).unwrap_or(0))
}

/// A column with a sum of money, which is empty when there was nothing to add up.
pub(crate) fn sum(row: &Row<'_>, column: usize) -> rusqlite::Result<Micros> {
    Ok(row.get::<_, Option<Micros>>(column)?.unwrap_or_default())
}
