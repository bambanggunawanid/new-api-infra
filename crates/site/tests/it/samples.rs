//! The examples of the documentation against the shapes that programs really get.

use blance_shapes::{Balance, Floor, Key, KeyCreated, LineKind, Live, Me, ModelCard, Page, Receipt, UsageReport};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::common::Plan;

fn reads<T: DeserializeOwned + serde::Serialize>(name: &str, value: &Value) {
    let read: T = serde_json::from_value(value.clone()).unwrap_or_else(|e| panic!("{name}: {e}\n{value}"));
    // Nothing is in the example that the shape does not have, and the other way round.
    assert_eq!(&serde_json::to_value(&read).unwrap(), value, "{name}");
}

/// The JSON samples behind a heading.
fn samples(md: &str) -> Vec<Value> {
    md.split("```json")
        .skip(1)
        .map(|s| s.split_once('\n').unwrap().1.split("\n```").next().unwrap())
        .map(|text| serde_json::from_str(text).unwrap_or_else(|e| panic!("{e}\n{text}")))
        .collect()
}

#[tokio::test]
async fn the_answers_of_the_account_api_have_the_real_shapes() {
    let md = Plan::default().open().await.get("/docs/account-api.md").await.text();
    let all = samples(&md);
    reads::<Balance>("balance", &all[0]);
    reads::<Me>("me", &all[1]);
    reads::<UsageReport>("usage", &all[2]);
    reads::<Receipt>("receipt", &all[3]);
    reads::<Page<ModelCard>>("models", &all[4]);
    reads::<Floor>("floor", &all[5]);
    reads::<Key>("key", &all[6]);
    reads::<KeyCreated>("created", &all[7]);
    for line in md.lines().filter_map(|l| l.strip_prefix("data: ")) {
        reads::<Live>("live", &serde_json::from_str(line).unwrap());
    }
}

#[tokio::test]
async fn every_kind_of_line_on_a_receipt_is_explained() {
    let md = Plan::default().open().await.get("/docs/account-api.md").await.text();
    let kinds = [
        LineKind::Input,
        LineKind::CacheWrite5m,
        LineKind::CacheWrite1h,
        LineKind::CacheRead,
        LineKind::Output,
        LineKind::Request,
        LineKind::Parts,
        LineKind::NotCharged,
    ];
    let missing: Vec<String> = kinds
        .iter()
        .map(|k| serde_json::to_value(k).unwrap().as_str().unwrap().to_owned())
        .filter(|name| !md.contains(&format!("`{name}`")))
        .collect();
    assert!(missing.is_empty(), "{missing:?}");
}
