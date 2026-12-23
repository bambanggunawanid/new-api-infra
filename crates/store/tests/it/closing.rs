//! How a store ends: everything is answered, every stream ends, and whoever asks again gets the same answer.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use blance_common::{KeyId, UserId};
use blance_shapes::{CapPeriod, Live};
use blance_store::{Admitted, StoreError, ledger};

use crate::common::*;
use crate::gate::Gate;

const MS: fn(u64) -> Duration = Duration::from_millis;

#[tokio::test(flavor = "multi_thread")]
async fn closing_while_thousands_wait_answers_everybody_with_the_truth() {
    let db = Db::shop().await;
    db.sql("CREATE TABLE t (n INTEGER) STRICT").await;
    let tasks: Vec<_> = (0..6_000i64)
        .map(|n| {
            tokio::spawn(db.store.write(move |tx| Ok::<_, StoreError>(tx.execute("INSERT INTO t VALUES (?1)", [n])?)))
        })
        .collect();
    tokio::time::sleep(MS(5)).await;
    let start = Instant::now();
    db.store.close().await.unwrap();
    let took = start.elapsed();
    let mut ok = 0i64;
    for task in tasks {
        match tokio::time::timeout(MS(5_000), task).await.expect("an answer").unwrap() {
            Ok(_) => ok += 1,
            Err(StoreError::Closed) => {}
            Err(other) => panic!("{other:?}"),
        }
    }
    let rows: i64 = db.second().one("SELECT count(*) FROM t").await;
    println!("closed in {took:?}, {ok} of 6000 were stored");
    assert_eq!(rows, ok);
}

/// A second TERM puts a time limit on `close`; whoever asks again afterwards learns how it ended.
#[tokio::test(flavor = "multi_thread")]
async fn closing_that_was_given_up_can_be_asked_again() {
    let db = Db::shop().await;
    let gate = Gate::shut(&db.store).reached().await;
    let closing = tokio::time::timeout(MS(100), db.store.close()).await;
    assert!(closing.is_err());
    gate.send(()).unwrap();
    for _ in 0..2 {
        let again = db.store.close().await;
        assert!(again.is_ok(), "everything was stored, the answer is {again:?}");
    }
    let (first, second) = tokio::join!(db.store.close(), db.store.close());
    assert!(first.is_ok() && second.is_ok());
}

/// A stream that opens while the store closes must end like all the others.
#[tokio::test(flavor = "multi_thread")]
async fn closing_ends_every_stream_also_those_that_open_meanwhile() {
    let mut hung = 0;
    for _ in 0..20 {
        let db = Db::shop().await;
        let stop = Arc::new(AtomicBool::new(false));
        let tasks: Vec<_> = (0..6)
            .map(|_| {
                let (store, stop) = (db.store.clone(), stop.clone());
                tokio::spawn(async move {
                    let mut listeners = Vec::new();
                    while !stop.load(Ordering::Relaxed) {
                        match store.listen(UserId(1)).await {
                            Ok((_, listener)) => listeners.push(listener),
                            Err(_) => break,
                        }
                    }
                    listeners
                })
            })
            .collect();
        tokio::time::sleep(MS(20)).await;
        db.store.close().await.unwrap();
        stop.store(true, Ordering::Relaxed);
        for task in tasks {
            for mut listener in task.await.unwrap() {
                let end = async { while listener.next().await.is_some() {} };
                hung += usize::from(tokio::time::timeout(MS(100), end).await.is_err());
            }
        }
    }
    assert_eq!(hung, 0, "streams that were opened while the store closed and never end");
}

/// A deploy that is taken back: the streams were closed with the jobs, and come back with them.
#[tokio::test]
async fn server_4_streams_open_again_when_the_jobs_come_back() {
    let db = Db::shop().await;
    assert!(db.store.take_active().await.unwrap());
    let (_, mut live) = db.store.listen(UserId(1)).await.unwrap();
    db.store.live().hang_up();
    assert_eq!(*live.next().await.unwrap(), Live::Resync);
    assert!(live.next().await.is_none());
    assert!(matches!(db.store.listen(UserId(1)).await, Err(StoreError::Closed)));
    assert!(db.store.take_active().await.unwrap());
    let (_, mut live) = db.store.listen(UserId(1)).await.unwrap();
    db.write(|tx| add_credit(tx, UserId(1), RP(5))).await;
    assert!(matches!(*live.next().await.unwrap(), Live::Balance { .. }));
}

/// `close` gives up after 20 s, however many settlements fail.
async fn close_with_failing(holds: usize) {
    let db = Db::shop().await;
    db.write(|tx| {
        add_credit(tx, UserId(1), RP(10_000_000))?;
        ledger::set_cap(tx, KeyId(1), RP(9_000_000), CapPeriod::Total, tx.now())
    })
    .await;
    let mut running = Vec::new();
    for _ in 0..holds {
        let slot = db.store.slot().unwrap();
        let store = db.store.clone();
        running.push(tokio::spawn(async move { store.reserve(slot, want(output(10))).await }));
    }
    let mut settling = Vec::new();
    let mut admitted = Vec::new();
    for task in running {
        let Admitted::Running(request) = task.await.unwrap().unwrap() else { panic!() };
        admitted.push(request);
    }
    db.sql(
        "CREATE TEMP TRIGGER broken BEFORE UPDATE ON main.requests BEGIN SELECT RAISE (ABORT, 'broken on purpose'); END",
    )
    .await;
    for request in admitted {
        let settle = used(request.request, 5);
        settling.push(request.settle(settle));
    }
    tokio::time::sleep(MS(3_000)).await;
    let start = Instant::now();
    let closed = tokio::time::timeout(MS(45_000), db.store.close()).await;
    println!("{holds} settlements that fail: close ended after {:?} with {closed:?}", start.elapsed());
    assert!(closed.is_ok(), "close has not ended after 45 s");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes a minute"]
async fn closing_gives_up_with_8_000_failing_settlements() {
    close_with_failing(8_000).await;
}
