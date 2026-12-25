use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use blance_testkit::{as_set, assert_json, assert_json_includes, eventually, free_port, json_differences};
use serde_json::json;
use tokio::time::Instant;

use crate::SOON;

#[tokio::test]
async fn a_check_is_repeated_until_it_passes() {
    let tries = AtomicU32::new(0);
    eventually(SOON, async || tries.fetch_add(1, Ordering::SeqCst) >= 3).await;
    assert_eq!(tries.load(Ordering::SeqCst), 4);
    let found = eventually(SOON, async || (tries.fetch_add(1, Ordering::SeqCst) > 5).then_some(7)).await;
    assert_eq!(found, 7);
    let value: u8 = eventually(SOON, async || "12".parse::<u8>()).await;
    assert_eq!(value, 12);
}

#[tokio::test]
#[should_panic(expected = "helpers.rs")]
async fn a_check_that_never_passes_names_its_place() {
    eventually(Duration::from_millis(20), async || false).await;
}

#[tokio::test]
async fn a_check_that_hangs_does_not_hide_the_deadline() {
    let start = Instant::now();
    let task = tokio::spawn(async {
        eventually(Duration::from_millis(30), async || std::future::pending::<Result<(), String>>().await).await;
    });
    assert!(task.await.unwrap_err().is_panic());
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[test]
fn json_is_compared_without_the_order_of_keys() {
    let a = json!({"a": 1, "b": {"c": [1, 2], "d": null}});
    assert_json(&a, &json!({"b": {"d": null, "c": [1, 2]}, "a": 1}));
    assert_json_includes(&a, &json!({"b": {"c": [1, 2]}}));
    let found = json_differences(&a, &json!({"a": 2, "b": {"c": [2, 1, 3]}, "e": true}));
    assert_eq!(
        found,
        [
            "$.a: 1, expected 2",
            "$.b.c: 2 entries, expected 3",
            "$.b.c[0]: 1, expected 2",
            "$.b.c[1]: 2, expected 1",
            "$.b.d: not expected, found null",
            "$.e: missing, expected true",
        ]
    );
    let (one, other) = (json!([{"x": 1, "y": [3, 2]}, 5]), json!([5, {"y": [2, 3], "x": 1}]));
    assert!(!json_differences(&one, &other).is_empty());
    assert_json(&as_set(&one), &as_set(&other));
}

#[test]
fn many_free_ports_are_all_different() {
    let ports: Vec<_> = (0..50).map(|_| free_port()).collect();
    let mut numbers: Vec<u16> = ports.iter().map(blance_testkit::Port::number).collect();
    numbers.sort_unstable();
    numbers.dedup();
    assert_eq!(numbers.len(), 50);
    // Nobody listens there: the address refuses connections.
    assert!(std::net::TcpStream::connect(ports[0].addr()).is_err());
    assert!(std::net::TcpListener::bind(ports[0].addr()).is_ok());
}
