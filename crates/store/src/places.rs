//! Where a sealed value belongs (35-security.md 7).
//!
//! A sealed value opens only with the same place it was sealed for. The place names everything that gives the value its
//! meaning, so a copy in another row, for another owner or for another address is worthless. Every crate takes the text
//! from here: one letter of difference, and a value never opens again.

use blance_common::{Id, KeyId, OperatorId, OrderId, Out, UserId};
use url::Url;

use crate::StoreError;
use crate::names::Subject;

pub fn user_email(user: UserId) -> String {
    format!("users.email_enc|{}", user.0)
}

pub fn user_password(user: UserId) -> String {
    format!("users.password_enc|{}", user.0)
}

pub fn signup_email(id: &str) -> String {
    format!("signups.email_enc|{id}")
}

pub fn signup_password(id: &str) -> String {
    format!("signups.password_enc|{id}")
}

pub fn proof_email(id: &str) -> String {
    format!("email_proofs.email_enc|{id}")
}

/// The secret of a second factor. `id` is the row of the customer or the operator.
pub fn totp_secret(subject: Subject, id: i64) -> String {
    format!("totp.secret_enc|{subject}|{id}")
}

pub fn api_key(key: KeyId, user: UserId) -> String {
    format!("api_keys.secret_enc|{}|{}", key.0, user.0)
}

/// A provider's key belongs to the address it is sent to: after a change of address it must be typed again.
pub fn provider_key(id: i64, base_url: &str) -> Result<String, StoreError> {
    let wrong = || StoreError::Unreadable("providers.base_url".to_owned());
    let url = Url::parse(base_url).map_err(|_| wrong())?;
    let host = url.host_str().ok_or_else(wrong)?;
    let port = url.port_or_known_default().ok_or_else(wrong)?;
    Ok(format!("provider_keys.secret_enc|{id}|{}://{host}:{port}", url.scheme()))
}

pub fn order_contact(order: OrderId) -> String {
    format!("orders.contact_enc|{order}")
}

pub fn operator_password(operator: OperatorId) -> String {
    format!("operators.password_enc|{}", operator.0)
}

pub fn outbox_facts(id: Id<Out>) -> String {
    format!("outbox.facts_enc|{id}")
}

pub fn outbox_target(id: Id<Out>) -> String {
    format!("outbox.target_enc|{id}")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use blance_common::Ms;
    use rusqlite::Connection;

    use super::*;

    #[test]
    fn every_sealed_column_has_exactly_one_place() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../migrations/0001_init.sql")).unwrap();
        let mut columns = db
            .prepare(
                "SELECT t.name || '.' || c.name FROM sqlite_schema t, pragma_table_info(t.name) c
                 WHERE t.type = 'table' AND c.name LIKE '%\\_enc' ESCAPE '\\'",
            )
            .unwrap();
        let schema: BTreeSet<String> = columns.query_map((), |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        let out = Id::random();
        let places = [
            user_email(UserId(1)),
            user_password(UserId(1)),
            signup_email("a"),
            signup_password("a"),
            proof_email("a"),
            totp_secret(Subject::User, 1),
            api_key(KeyId(1), UserId(2)),
            provider_key(1, "https://api.example.com/v1").unwrap(),
            order_contact(OrderId::new(Ms::new(0))),
            operator_password(OperatorId(1)),
            outbox_facts(out),
            outbox_target(out),
        ];
        let ours: BTreeSet<String> = places.iter().map(|p| p.split('|').next().unwrap().to_owned()).collect();
        assert_eq!(ours, schema);
    }

    #[test]
    fn a_provider_key_belongs_to_scheme_host_and_port() {
        let place = |url| provider_key(3, url).unwrap();
        assert_eq!(place("https://api.example.com"), "provider_keys.secret_enc|3|https://api.example.com:443");
        assert_eq!(place("https://API.example.com:443/v1/"), place("https://api.example.com"));
        assert_ne!(place("https://api.example.com:8443"), place("https://api.example.com"));
        assert_ne!(place("http://api.example.com"), place("https://api.example.com"));
        assert!(provider_key(3, "not an address").is_err());
    }
}
