//! E46, the part that runs with every change: a small leak test. The long one is `crates/bench/soak.sh`.
#![allow(clippy::unwrap_used, reason = "a test")]

use std::time::Duration;

use blance_bench::soak::{Size, run};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e46_two_servers_give_everything_back_after_requests_of_all_kinds() {
    let curve = run(Size {
        requests: 4_000,
        lasts: Duration::ZERO,
        rounds: 4,
        at_once: 60,
        long_streams: 10,
        dashboards: 8,
        every: Duration::from_secs(1),
        // Two thousand requests on each server after the warm-up: 5 KB for each is a leak. Usual are up to 5 MB.
        growth: 10.0,
        rest: Duration::ZERO,
    })
    .await;
    println!("{}", curve.text());
    assert_eq!(curve.leaks(), Vec::<String>::new());
    assert_eq!(curve.strange(), Vec::<String>::new());
    // The kinds were really there.
    let count = |kind: &str| curve.ends.iter().filter(|(end, _)| end.contains(kind)).map(|(_, n)| n).sum::<usize>();
    for kind in ["message stream: 200", "chat stream: 200", "responses stream: 200", "message stream from GPT: 200"] {
        assert!(count(kind) > 50, "{kind}: {:#?}", curve.ends);
    }
    assert!(count("left") * 5 > curve.points.last().unwrap().requests, "{:#?}", curve.ends);
}
