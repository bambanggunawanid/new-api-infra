//! A database of the real server with one customer, one key and one model on sale, so that customers can ask real questions.

use blance_money::Micros;
use blance_store::settings;
use blance_testkit::TestDb;
use serde_json::json;

/// Where `model-maker` listens on the test machine: the address that a server reaches it at.
const MAKER: &str = "http://172.30.5.1:9999";

pub struct Seeded {
    pub database: Vec<u8>,
    pub key: String,
}

/// The master key is the one of [`TestDb::masters`]; `machine.rs` writes the same into `.env`.
pub fn database() -> Seeded {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let db = TestDb::new();
        db.write(|tx| {
            let one = json!("Example 1");
            let many = json!(1_000_000);
            let wanted = [
                ("operator.company", &one),
                ("operator.address", &one),
                ("operator.registration", &one),
                ("operator.privacy_contact", &one),
                ("limits.per_minute", &many),
                ("limits.running", &many),
                ("limits.new_per_minute", &many),
                ("limits.new_running", &many),
            ];
            for (key, value) in wanted {
                settings::set(tx, key, value, "operator:test").unwrap();
            }
            Ok(())
        })
        .await;
        let provider = db.provider("Maker", MAKER, "test-provider-key-0001").await;
        db.model("small-1", provider).await;
        let buyer = db.customer_with("sari", |new| new.credit = Micros::rupiah(900_000_000)).await;
        let key = db.key_with(&buyer, |new| new.cap = Micros::rupiah(900_000_000)).await;
        let copy = db.folder().join("copy.db");
        db.store.backup_into(copy.clone()).await.unwrap();
        Seeded { database: std::fs::read(copy).unwrap(), key: key.secret.expose().clone() }
    })
}
