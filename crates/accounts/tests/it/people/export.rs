use blance_accounts::OpsError;
use blance_accounts::operators::By;
use std::collections::BTreeMap;
use std::io::{Cursor, Read as _};

use blance_accounts::Role;
use blance_accounts::people::ExportError;
use blance_money::Micros;
use futures_util::TryStreamExt as _;

use super::*;

/// The files by name.
async fn unpack(
    stream: impl futures_util::Stream<Item = Result<bytes::Bytes, blance_store::StoreError>>,
) -> BTreeMap<String, String> {
    let parts: Vec<bytes::Bytes> = std::pin::pin!(stream).try_collect().await.unwrap();
    assert!(parts.len() > 10, "it comes in pieces");
    let mut zip = zip::ZipArchive::new(Cursor::new(parts.concat())).unwrap();
    let mut files = BTreeMap::new();
    for number in 0..zip.len() {
        let mut file = zip.by_index(number).unwrap();
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        files.insert(file.name().unwrap().into_owned(), text);
    }
    files
}

fn rows(text: &str) -> Vec<BTreeMap<String, String>> {
    csv::Reader::from_reader(text.as_bytes()).deserialize().map(Result::unwrap).collect()
}

/// E04: the export holds all of A and nothing of B.
#[tokio::test]
async fn an_export_holds_everything_of_one_customer_and_nothing_of_another() {
    let shop = Shop::open().await;
    let provider = shop.db.provider("maker", "https://api.example.com", "provider-secret-0001").await;
    let model = shop.db.model("small-1", provider).await;
    let mut ids = Vec::new();
    for name in ["budi", "ayu"] {
        let buyer = shop.customer(name).await;
        shop.db.credit(buyer.user, Micros::rupiah(1_000_000)).await;
        let key = shop.db.key_with(&buyer, |key| key.name = format!("=key of {name}")).await;
        // More than one portion of 500 rows, and several at the same moment.
        for _ in 0..if name == "budi" { 1_003 } else { 3 } {
            shop.db.request(&key, &model, 10).await;
        }
        shop.db.order(&buyer).await;
        shop.browser_of(name).await;
        ids.push((buyer, key));
    }
    let mut browser = shop.browser_of("budi").await;
    let visit = shop.visit(&mut browser).await;
    let files = unpack(shop.accounts.export(&visit).await.unwrap()).await;
    let ((budi, key), (ayu, her_key)) = (&ids[0], &ids[1]);

    let account: serde_json::Value = serde_json::from_str(&files["account.json"]).unwrap();
    assert_eq!((&account["username"], &account["email"]), (&"budi".into(), &"budi@example.com".into()));
    let requests = rows(&files["requests.csv"]);
    assert_eq!(requests.len(), 1_003);
    let ids: std::collections::BTreeSet<_> = requests.iter().map(|row| &row["request_id"]).collect();
    assert_eq!(ids.len(), 1_003, "each once");
    assert!(requests.iter().all(|row| row["key_id"] == key.id.to_string() && row["cost_idr"].ends_with(".000000")));
    assert_eq!(rows(&files["credit.csv"])[0]["amount_idr"], "1000000.000000");
    assert_eq!(rows(&files["payments.csv"]).len(), 1);
    let keys = rows(&files["keys.csv"]);
    assert_eq!(keys[0]["name"], "'=key of budi", "no formula for a spreadsheet");
    let spent: f64 = rows(&files["usage_by_hour.csv"]).iter().map(|row| row["cost_idr"].parse::<f64>().unwrap()).sum();
    let costs: f64 = requests.iter().map(|row| row["cost_idr"].parse::<f64>().unwrap()).sum();
    assert!((spent - costs).abs() < 0.001, "details and totals agree: {spent} {costs}");
    assert!(rows(&files["security_events.csv"]).iter().any(|row| row["kind"] == "signed_in"));

    let whole: String = files.values().cloned().collect();
    for hers in [ayu.id.to_string(), "ayu@example.com".to_owned(), her_key.id.to_string(), "key of ayu".to_owned()] {
        assert!(!whole.contains(&hers), "{hers}");
    }
    for never in [key.secret.expose().as_str(), "$argon2id$", "provider-secret", "maker"] {
        assert!(!whole.contains(never), "{never}");
    }
    assert!(whole.contains(&budi.id.to_string()));

    // The same file for an operator who answers a request.
    let ops = shop.db.operator("rina", Role::Owner).await;
    let note = || "answers his letter".to_owned();
    let theirs = unpack(shop.accounts.export_for(By::host("root"), budi.id, note()).await.unwrap()).await;
    assert_eq!(theirs["requests.csv"], files["requests.csv"]);
    let without = shop.accounts.export_for(By::operator(&ops.visit), budi.id, note()).await.map(drop);
    assert!(matches!(without, Err(OpsError::CodeNeeded)));
    assert!(shop.accounts.export_for(By::host("root"), blance_common::Id::random(), note()).await.is_err());
}

#[tokio::test]
async fn an_export_can_be_made_five_times_an_hour() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    let mut browser = shop.browser_of("budi").await;
    let visit = shop.visit(&mut browser).await;
    for _ in 0..5 {
        drop(shop.accounts.export(&visit).await.unwrap());
    }
    assert!(matches!(shop.accounts.export(&visit).await.map(drop), Err(ExportError::TooMany)));
}
