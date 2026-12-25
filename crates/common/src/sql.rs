//! How ids and times are stored: numbers for times and rows, text for public ids.

use rusqlite::types::{Assign, FromSql, FromSqlError, FromSqlResult, ToSql, ValueRef};

use crate::{Country, Id, KeyId, ModelId, Ms, OperatorId, OrderId, Prefix, PriceId, ProviderId, RequestId, UserId};

impl ToSql for Ms {
    fn to_sql(&self, to: Assign<'_>) -> rusqlite::Result<()> {
        to.assign_int(self.get())
    }
}

impl FromSql for Ms {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        value.as_i64().map(Self::new)
    }
}

macro_rules! rows {
    ($($name:ident),*) => {$(
        impl ToSql for $name {
            fn to_sql(&self, to: Assign<'_>) -> rusqlite::Result<()> {
                to.assign_int(self.0)
            }
        }
        impl FromSql for $name {
            fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
                value.as_i64().map(Self)
            }
        }
    )*};
}
rows!(UserId, KeyId, ModelId, ProviderId, PriceId, RequestId, OperatorId);

impl<K: Prefix> ToSql for Id<K> {
    fn to_sql(&self, to: Assign<'_>) -> rusqlite::Result<()> {
        self.to_string().to_sql(to)
    }
}

impl<K: Prefix> FromSql for Id<K> {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        value.as_str()?.parse().map_err(FromSqlError::other)
    }
}

impl ToSql for OrderId {
    fn to_sql(&self, to: Assign<'_>) -> rusqlite::Result<()> {
        self.as_str().to_sql(to)
    }
}

impl FromSql for OrderId {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        value.as_str()?.parse().map_err(FromSqlError::other)
    }
}

impl ToSql for Country {
    fn to_sql(&self, to: Assign<'_>) -> rusqlite::Result<()> {
        self.as_str().to_sql(to)
    }
}

impl FromSql for Country {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        Self::parse(value.as_str()?).ok_or(FromSqlError::InvalidType)
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;
    use crate::Key;

    #[test]
    fn values_come_back_as_they_went_in() {
        let db = Connection::open_in_memory().unwrap();
        let (time, row, id) = (Ms::new(1_798_009_200_123), KeyId(41), Id::<Key>::random());
        let (order, country) = (OrderId::new(time), Country::parse("ID").unwrap());
        let read: (Ms, KeyId, Id<Key>, OrderId, Country) = db
            .query_row("SELECT ?1, ?2, ?3, ?4, ?5", (time, row, id, order, country), |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .unwrap();
        assert_eq!(read, (time, row, id, order, country));
        assert!(db.query_row("SELECT 'key_broken'", (), |r| r.get::<_, Id<Key>>(0)).is_err());
    }
}
