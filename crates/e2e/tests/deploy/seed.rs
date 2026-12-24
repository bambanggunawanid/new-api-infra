//! The database of a shop that has been open for a while.

use blance_e2e::{Person, customer_in};
use blance_money::Micros;
use blance_store::settings;
use blance_testkit::TestDb;
use serde_json::json;

/// Where `model-maker` listens on the test machine: the address at which a server reaches it.
const MAKER: &str = "http://172.30.5.1:9999";

/// How many customers there are who only forget their passwords.
pub const FORGETFUL: usize = 60;

pub struct Seeded {
    pub database: Vec<u8>,
    /// The key of the customers who ask all the time.
    pub key: String,
}

/// Somebody who can sign in and has a key.
pub struct Customer {
    pub person: Person,
    pub key: String,
    /// Another key of his, for somebody who wants to delete it: its secret and its number.
    pub spare: (String, String),
}

/// The master key is the one of [`TestDb::masters`]; `machine.rs` writes the same into `.env`.
pub async fn shop() -> (Seeded, Customer) {
    let db = TestDb::new();
    db.write(|tx| {
        let (one, many) = (json!("Example 1"), json!(1_000_000));
        let names = ["operator.company", "operator.address", "operator.registration", "operator.privacy_contact"];
        let limits = ["limits.per_minute", "limits.running", "limits.new_per_minute", "limits.new_running"];
        for (key, value) in names.map(|name| (name, &one)).into_iter().chain(limits.map(|name| (name, &many))) {
            settings::set(tx, key, value, "operator:test").unwrap();
        }
        settings::set(tx, "brand.support_email", &json!("help@example.com"), "operator:test").unwrap();
        Ok(())
    })
    .await;
    let provider = db.provider("Maker", MAKER, "test-provider-key-0001").await;
    db.model("small-1", provider).await;
    let rich = Micros::rupiah(900_000_000);
    let sari = db.customer_with("sari", |new| new.credit = rich).await;
    let key = db.key_with(&sari, |new| new.cap = rich).await;
    let budi = customer_in(&db, "budi", 1_000_000).await;
    let budis = db.key_with(&budi.buyer, |new| new.cap = Micros::rupiah(1_000_000)).await;
    let spare = db.key(&budi.buyer).await;
    for number in 0..FORGETFUL {
        customer_in(&db, &format!("wanda{number}"), 0).await;
    }
    let copy = db.folder().join("copy.db");
    db.store.backup_into(copy.clone()).await.unwrap();
    let seeded = Seeded { database: std::fs::read(copy).unwrap(), key: key.secret.expose().clone() };
    let spare = (spare.secret.expose().clone(), spare.id.to_string());
    (seeded, Customer { person: budi, key: budis.secret.expose().clone(), spare })
}
