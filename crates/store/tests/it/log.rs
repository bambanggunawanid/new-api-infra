//! Readers and the log of the database: neither may stop the money, and the log may not grow without end.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use blance_common::KeyId;
use blance_store::{Admitted, StoreError, ledger};

use crate::common::*;
use crate::worker::{on_disk, rich_shop};

const MS: fn(u64) -> Duration = Duration::from_millis;

fn megabytes(database: &Path) -> u64 {
    std::fs::metadata(database.with_extension("db-wal")).map_or(0, |file| file.len() >> 20)
}

fn files_open(path: &Path) -> usize {
    std::fs::read_dir("/proc/self/fd")
        .unwrap()
        .filter_map(|entry| std::fs::read_link(entry.ok()?.path()).ok())
        .filter(|target| target == path)
        .count()
}

/// Eight readers at most, also when the pages that asked have been closed meanwhile.
#[tokio::test(flavor = "multi_thread")]
async fn reads_of_callers_that_went_away_are_still_bounded() {
    let db = Db::shop().await;
    let (now, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    for _ in 0..60 {
        let (now, most) = (now.clone(), most.clone());
        let read = db.store.read(move |c| {
            most.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
            let _: i64 = c.query_row("SELECT count(*) FROM requests", (), |r| r.get(0))?;
            std::thread::sleep(MS(100));
            now.fetch_sub(1, Ordering::SeqCst);
            Ok::<_, StoreError>(())
        });
        // The customer closes the page after 3 ms.
        let _ = tokio::time::timeout(MS(3), read).await;
    }
    eventually("all reads ended", async || now.load(Ordering::SeqCst) == 0).await;
    let most = most.load(Ordering::SeqCst);
    assert!(most <= 8, "{most} reads ran at once");
    // Beside the readers: the writer and the watcher.
    eventually("their connections are closed", async || files_open(&db.path) <= 10).await;
}

/// The store does not wait for ever for a read whose caller has gone away, but it does wait.
#[tokio::test(flavor = "multi_thread")]
async fn closing_waits_for_reads_of_callers_that_went_away() {
    let db = Db::shop().await;
    let ended = Arc::new(AtomicBool::new(false));
    let (began, wait) = tokio::sync::oneshot::channel();
    let flag = ended.clone();
    let read = tokio::spawn(db.store.read(move |_| {
        let _ = began.send(());
        std::thread::sleep(MS(300));
        flag.store(true, Ordering::SeqCst);
        Ok::<_, StoreError>(())
    }));
    wait.await.unwrap();
    read.abort();
    db.store.close().await.unwrap();
    assert!(ended.load(Ordering::SeqCst));
    assert!(matches!(db.store.read(|_| Ok::<_, StoreError>(())).await, Err(StoreError::Closed)));
}

/// A page or a backup reads for a while and somebody asks for a checkpoint: money must not wait.
#[tokio::test(flavor = "multi_thread")]
async fn checkpoint_behind_a_long_reader_does_not_stop_money() {
    let db = Db::shop().await;
    let other = db.second();
    let (began, wait) = tokio::sync::oneshot::channel();
    let reader = tokio::spawn(db.store.read(move |c| {
        let _: i64 = c.query_row("SELECT count(*) FROM requests", (), |r| r.get(0))?;
        let _ = began.send(());
        std::thread::sleep(MS(3_000));
        Ok::<_, StoreError>(())
    }));
    wait.await.unwrap();
    db.request(10).await;
    let store = db.store.clone();
    let checkpoint = tokio::spawn(async move { store.checkpoint().await });
    tokio::time::sleep(MS(50)).await;
    let start = Instant::now();
    let slot = other.store.slot().unwrap();
    let elsewhere = tokio::spawn({
        let store = other.store.clone();
        async move { (store.reserve(slot, want(output(10))).await.map(|_| ()), start.elapsed()) }
    });
    let here = db.store.reserve(db.store.slot().unwrap(), want(output(10))).await.map(|_| ());
    let waited = start.elapsed();
    let elsewhere = elsewhere.await.unwrap();
    println!(
        "checkpoint {:?}; reserve here {here:?} after {waited:?}; on the other server {elsewhere:?}",
        checkpoint.await
    );
    let wal = || std::fs::metadata(db.path.with_extension("db-wal")).unwrap().len();
    assert!(wal() > 0);
    reader.await.unwrap().unwrap();
    // Nobody asks a second time: what was erased must still leave the log.
    eventually("the store has tried again by itself", async || wal() == 0).await;
    assert!(waited < MS(1_000) && elsewhere.1 < MS(1_000), "a reserve waited {waited:?}, elsewhere {:?}", elsewhere.1);
}

/// Eight readers that always overlap: without a break the log could never begin anew.
#[tokio::test(flavor = "multi_thread")]
async fn a_large_log_is_emptied_although_readers_overlap() {
    let db = Db::shop().await;
    db.sql("CREATE TABLE big (b BLOB) STRICT").await;
    let stop = Arc::new(AtomicBool::new(false));
    let readers: Vec<_> = (0..8)
        .map(|n| {
            let (store, stop) = (db.store.clone(), stop.clone());
            tokio::spawn(async move {
                tokio::time::sleep(MS(n * 3)).await;
                while !stop.load(Ordering::Relaxed) {
                    let read = store.read(|c| {
                        ledger::can_start(c, KeyId(1))?;
                        std::thread::sleep(MS(25));
                        Ok::<_, StoreError>(())
                    });
                    read.await.unwrap();
                }
            })
        })
        .collect();
    let mut most = 0;
    for _ in 0..120 {
        db.sql("INSERT INTO big VALUES (zeroblob(1000000))").await;
        most = most.max(megabytes(&db.path));
        tokio::time::sleep(MS(10)).await;
    }
    eventually("the log is small", async || megabytes(&db.path) < 48).await;
    stop.store(true, Ordering::Relaxed);
    for reader in readers {
        reader.await.unwrap();
    }
    println!("120 MB were written, the log had {most} MB at most");
    assert!(most < 100, "{most} MB");
}

async fn wal_under_load(readers: usize, hold: Duration, seconds: u64) -> (u64, Vec<u64>) {
    let folder = on_disk();
    let path = folder.path().join("blance.db");
    let store = rich_shop(&path).await;
    let stop = Arc::new(AtomicBool::new(false));
    let pairs = Arc::new(AtomicUsize::new(0));
    let mut tasks = Vec::new();
    for _ in 0..readers {
        let (store, stop) = (store.clone(), stop.clone());
        tasks.push(tokio::spawn(async move {
            while !stop.load(Ordering::Relaxed) {
                store
                    .read(move |c| {
                        ledger::can_start(c, KeyId(1))?;
                        std::thread::sleep(hold);
                        Ok::<_, StoreError>(())
                    })
                    .await
                    .unwrap();
            }
        }));
    }
    for _ in 0..64 {
        let (store, stop, pairs) = (store.clone(), stop.clone(), pairs.clone());
        tasks.push(tokio::spawn(async move {
            while !stop.load(Ordering::Relaxed) {
                let slot = store.slot().unwrap();
                let Admitted::Running(running) = store.reserve(slot, want(output(10))).await.unwrap() else { panic!() };
                let settle = used(running.request, 1);
                running.settle(settle).await.unwrap();
                pairs.fetch_add(1, Ordering::Relaxed);
            }
        }));
    }
    let mut sizes = Vec::new();
    for _ in 0..seconds {
        tokio::time::sleep(MS(1_000)).await;
        sizes.push(megabytes(&path));
    }
    stop.store(true, Ordering::Relaxed);
    for task in tasks {
        task.await.unwrap();
    }
    (pairs.load(Ordering::Relaxed) as u64 / seconds, sizes)
}

/// Readers that overlap keep the log from ever beginning again.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement"]
async fn measure_the_log_while_readers_overlap() {
    let alone = wal_under_load(0, MS(0), 8).await;
    println!("no readers: {} pairs a second, log in MB after each second {:?}", alone.0, alone.1);
    let short = wal_under_load(8, MS(0), 12).await;
    println!("8 short readers: {} pairs a second, log in MB {:?}", short.0, short.1);
    let busy = wal_under_load(8, MS(25), 20).await;
    println!("8 readers of 25 ms: {} pairs a second, log in MB {:?}", busy.0, busy.1);
    let most = *busy.1.iter().max().unwrap();
    assert!(most <= 100, "the log had {most} MB");
}
