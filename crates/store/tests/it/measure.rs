//! Measurements on the real disk. They are not part of the normal run, because they need the machine for themselves and
//! an optimised build:
//!
//! `cargo nextest run --release -p blance-store --run-ignored only measure --no-capture`

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use blance_common::{Id, KeyId, UserId};
use blance_money::{Ask, Usage};
use blance_shapes::CapPeriod;
use blance_store::ledger::{self, Ending, Reserve, Settle};
use blance_store::{Admitted, Store, StoreError};

use crate::common::*;
use crate::worker::system;

/// A shop on the disk with so many customers, each with one key and plenty of credit.
async fn busy_shop(customers: i64) -> (Store, tempfile::TempDir) {
    // MEASURE_IN=/dev/shm shows what is left when the disk costs nothing.
    let place = std::env::var_os("MEASURE_IN").map_or_else(std::env::temp_dir, Into::into);
    let folder = tempfile::tempdir_in(place).unwrap();
    let store = Store::open(folder.path().join("blance.db"), system()).unwrap();
    store
        .write(move |tx| {
            shop(tx)?;
            for n in 0..customers {
                let user = customer(tx, &format!("busy{n}"))?;
                add_credit(tx, user, RP(500_000_000))?;
                key(tx, user, RP(400_000_000), CapPeriod::Month)?;
            }
            Ok::<_, StoreError>(())
        })
        .await
        .unwrap();
    store.go_live("blue").await.unwrap();
    (store, folder)
}

/// A request as the relay makes it: Rp 100 are held, Rp 40 are used.
fn typical(key: i64) -> Reserve {
    let ask = Ask { input: RP(50), output_rate: 1_000_000, asked: 50, floor: 50 };
    Reserve { id: Id::random(), key: KeyId(key), ..want(ask) }
}

fn finished() -> Settle {
    let usage = Usage { input: 20, read: 10, output: 10, ..Usage::default() };
    Settle {
        usage,
        http_status: Some(200),
        stop_reason: Some("end_turn".to_owned()),
        core_us: Some(700),
        upstream_id: Some("msg_01AbCdEfGhIjKlMnOpQrStUv".to_owned()),
        ..Settle::new(blance_common::RequestId(0), Ending::Ok)
    }
}

async fn pair(store: &Store, key: i64) -> (Duration, Duration) {
    let start = Instant::now();
    let slot = store.slot().unwrap();
    let Admitted::Running(running) = store.reserve(slot, typical(key)).await.unwrap() else { panic!("refused") };
    let reserved = start.elapsed();
    running.settle(finished()).await.unwrap();
    (reserved, start.elapsed() - reserved)
}

fn percentile(times: &mut [Duration], percent: usize) -> f64 {
    times.sort_unstable();
    times[(times.len() * percent / 100).min(times.len() - 1)].as_secs_f64() * 1e3
}

fn show(what: &str, times: &mut [Duration]) -> f64 {
    let (p50, p95, p99) = (percentile(times, 50), percentile(times, 95), percentile(times, 99));
    println!("{what}: p50 {p50:.3} ms, p95 {p95:.3} ms, p99 {p99:.3} ms");
    p50
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "a measurement"]
async fn measure_a_lone_reserve_takes_less_than_a_millisecond() {
    let (store, _folder) = busy_shop(4).await;
    let (mut reserves, mut settles) = (Vec::new(), Vec::new());
    for _ in 0..5_000 {
        let (reserve, settle) = pair(&store, 2).await;
        reserves.push(reserve);
        settles.push(settle);
    }
    let p50 = show("a lone reserve", &mut reserves);
    show("a lone settle", &mut settles);
    store.close().await.unwrap();
    assert!(p50 < 1.0, "{p50} ms");
}

async fn many(store: &Store, tasks: usize, customers: i64, time: Duration) -> (u64, Vec<Duration>) {
    let done = Arc::new(AtomicU64::new(0));
    let until = Instant::now() + time;
    let tasks: Vec<_> = (0..tasks)
        .map(|n| {
            let (store, done) = (store.clone(), done.clone());
            let key = 2 + i64::try_from(n).unwrap() % customers;
            tokio::spawn(async move {
                let mut times = Vec::new();
                while Instant::now() < until {
                    times.push(pair(&store, key).await.0);
                    done.fetch_add(1, Ordering::Relaxed);
                }
                times
            })
        })
        .collect();
    let mut times = Vec::new();
    for task in tasks {
        times.extend(task.await.unwrap());
    }
    (done.load(Ordering::Relaxed), times)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "a measurement"]
async fn measure_64_tasks_make_5_000_pairs_a_second() {
    for (tasks, customers) in [(1, 1), (8, 8), (64, 32), (64, 1)] {
        let (store, _folder) = busy_shop(32).await;
        let time = Duration::from_secs(5);
        let (pairs, mut times) = many(&store, tasks, customers, time).await;
        let rate = pairs as f64 / time.as_secs_f64();
        println!("{tasks} tasks, {customers} customers: {rate:.0} pairs a second");
        show("  reserve", &mut times);
        let violations = store.read(ledger::check).await.unwrap();
        assert!(violations.is_empty(), "{violations:?}");
        store.close().await.unwrap();
        assert!(tasks < 64 || rate >= 5_000.0, "{rate} pairs a second");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "a measurement"]
async fn measure_a_live_view_costs_little() {
    let (store, _folder) = busy_shop(4).await;
    let time = async || {
        let mut times = Vec::new();
        for _ in 0..3_000 {
            let (reserve, settle) = pair(&store, 2).await;
            times.push(reserve + settle);
        }
        times
    };
    show("a pair nobody watches", &mut time().await);
    let (_, mut live) = store.listen(UserId(3)).await.unwrap();
    let listening = tokio::spawn(async move {
        let mut events = 0u64;
        while live.next().await.is_some() {
            events += 1;
        }
        events
    });
    show("a pair with a live view", &mut time().await);
    store.close().await.unwrap();
    println!("{} events", listening.await.unwrap());
}

fn resident_megabytes() -> f64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("VmRSS:")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse::<f64>().unwrap() / 1024.0
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "a measurement"]
async fn measure_memory_is_flat_after_200_000_requests() {
    let (store, _folder) = busy_shop(32).await;
    let mut resident = Vec::new();
    for _ in 0..8 {
        let tasks: Vec<_> = (0..64)
            .map(|n| {
                let store = store.clone();
                tokio::spawn(async move {
                    for _ in 0..391 {
                        pair(&store, 2 + n % 32).await;
                    }
                })
            })
            .collect();
        for task in tasks {
            task.await.unwrap();
        }
        resident.push(resident_megabytes());
    }
    let requests: i64 = store
        .read(|c| Ok::<_, StoreError>(c.query_row("SELECT count(*) FROM requests", (), |r| r.get(0))?))
        .await
        .unwrap();
    println!("{requests} requests, resident after each eighth: {resident:.1?} MB");
    // The first quarter fills the page cache; after that nothing may grow with the number of requests.
    let growth = resident[7] - resident[1];
    assert!(requests >= 200_000 && growth < 4.0, "{growth:.1} MB more after 150 000 further requests");
    let start = Instant::now();
    assert!(store.read(ledger::check).await.unwrap().is_empty());
    println!("the invariants over {requests} requests: {:?}", start.elapsed());
    let copy = _folder.path().join("copy.db");
    let start = Instant::now();
    store.backup_into(&copy).await.unwrap();
    println!("a copy: {:?}, {} bytes a request", start.elapsed(), std::fs::metadata(&copy).unwrap().len() / 200_000);
    store.close().await.unwrap();
}

/// An emergency stop from the host while the only server is busy. The command has no lease.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "a measurement"]
async fn measure_a_host_command_gets_its_turn_beside_a_busy_server() {
    for with_lease in [false, true] {
        let (store, folder) = busy_shop(32).await;
        let command = Store::open_existing(folder.path().join("blance.db"), system()).unwrap();
        if with_lease {
            command.go_live("green").await.unwrap();
        }
        tokio::time::sleep(Duration::from_millis(1_500)).await;
        let stop = Arc::new(AtomicBool::new(false));
        let tasks: Vec<_> = (0..64)
            .map(|n| {
                let (store, stop) = (store.clone(), stop.clone());
                tokio::spawn(async move {
                    let mut pairs = 0u64;
                    while !stop.load(Ordering::Relaxed) {
                        pair(&store, 2 + n % 32).await;
                        pairs += 1;
                    }
                    pairs
                })
            })
            .collect();
        let (mut times, mut busy) = (Vec::new(), 0);
        let start = Instant::now();
        let seconds = 15;
        while start.elapsed() < Duration::from_secs(seconds) {
            let begun = Instant::now();
            let done = command.write(|tx| blance_store::jobs::finished(tx, "disk", None, None)).await;
            busy += usize::from(done.is_err());
            times.push(begun.elapsed());
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        stop.store(true, Ordering::Relaxed);
        let mut pairs = 0;
        for task in tasks {
            pairs += task.await.unwrap();
        }
        println!("command with a lease: {with_lease}; {} pairs a second beside it; refused {busy}", pairs / seconds);
        show("  a write of the command", &mut times);
        let slowest = times.iter().max().unwrap();
        println!("  slowest {slowest:?}");
        assert!(busy == 0 && *slowest < Duration::from_secs(1), "{busy} refused, slowest {slowest:?}");
    }
}

/// What a request really does: the look on a read connection before its body is read, then reserve and settle.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "a measurement"]
async fn measure_requests_with_their_first_look() {
    for looks in [0usize, 1, 3] {
        let (store, _folder) = busy_shop(32).await;
        let until = Instant::now() + Duration::from_secs(5);
        let tasks: Vec<_> = (0..64)
            .map(|n| {
                let (store, key) = (store.clone(), 2 + n % 32);
                tokio::spawn(async move {
                    let mut requests = 0;
                    while Instant::now() < until {
                        for _ in 0..looks {
                            store.read(move |c| ledger::can_start(c, KeyId(key))).await.unwrap();
                        }
                        pair(&store, key).await;
                        requests += 1;
                    }
                    requests
                })
            })
            .collect();
        let mut requests = 0;
        for task in tasks {
            requests += task.await.unwrap();
        }
        println!("{looks} looks before each request: {} requests a second", requests / 5);
    }
}
