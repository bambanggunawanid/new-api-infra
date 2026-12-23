//! Servers that are killed or stopped at the worst moment, and a disk that is full.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use blance_common::{Clock as _, KeyId, Ms, SystemClock, UserId, random_bytes};
use blance_store::journal::{Closed, ClosedKind};
use blance_store::names::StateBy;
use blance_store::{Admitted, Store, StoreError, inspect, ledger};
use rusqlite::Connection;

use crate::common::*;
use crate::worker::{Worker, on_disk, open, rich_shop, system};

const MS: fn(u64) -> Duration = Duration::from_millis;

fn random(below: u64) -> u64 {
    u64::from_le_bytes(random_bytes()) % below
}

/// Two servers start on an empty folder and are killed at any moment: the next one always finds or makes a database.
async fn kill_while_it_is_made(times: u32) {
    let mut seen = [0; 3];
    for _ in 0..times {
        let folder = on_disk();
        let path = folder.path().join("blance.db");
        let mut workers = [Worker::start("write once", &path), Worker::start("write once", &path)];
        for worker in &mut workers {
            std::thread::sleep(Duration::from_micros(random(12_000)));
            worker.kill();
        }
        let size = std::fs::metadata(&path).map_or(0, |f| f.len());
        seen[usize::from(size > 0) + usize::from(size >= 100_000)] += 1;
        let store = Store::open(&path, system()).unwrap_or_else(|e| panic!("size {size}: {e}"));
        store.write(shop).await.unwrap();
        store.close().await.unwrap();
        let found = inspect(&path, SystemClock.now()).unwrap();
        assert!(found.is_good(), "{found:?}");
    }
    println!("killed with an empty or no file {}, a small one {}, a whole one {}", seen[0], seen[1], seen[2]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_is_killed_while_it_makes_the_database_leaves_no_ruin() {
    kill_while_it_is_made(8).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes a minute"]
async fn a_server_that_is_killed_120_times_while_it_makes_the_database_leaves_no_ruin() {
    kill_while_it_is_made(120).await;
}

/// Whether somebody has the write lock at this moment.
fn is_locked(path: &Path) -> bool {
    let c = Connection::open(path).unwrap();
    c.busy_timeout(Duration::ZERO).unwrap();
    c.execute_batch("BEGIN IMMEDIATE; ROLLBACK").is_err()
}

/// A server is stopped for longer than its lease lives, its holds are given back, and then it goes on.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes a minute"]
async fn money_3_3_a_server_that_was_stopped_for_a_minute_settles_late() {
    let folder = on_disk();
    let path = folder.path().join("blance.db");
    let store = rich_shop(&path).await;
    store.go_live("blue").await.unwrap();
    assert!(store.take_active().await.unwrap());
    let mut worker = Worker::start("sell and tell", &path);
    let name = worker.next();
    tokio::time::sleep(MS(500)).await;
    // How often does a pause catch it with the lock in its hand?
    let mut with_lock = 0;
    for _ in 0..40 {
        worker.signal("-STOP");
        std::thread::sleep(MS(3));
        with_lock += usize::from(is_locked(&path));
        worker.signal("-CONT");
        std::thread::sleep(MS(random(20)));
    }
    loop {
        worker.signal("-STOP");
        std::thread::sleep(MS(3));
        if !is_locked(&path) {
            break;
        }
        worker.signal("-CONT");
        std::thread::sleep(MS(7));
    }
    let holds = |store: Store| async move {
        store
            .read(|c| Ok::<i64, StoreError>(c.query_row("SELECT count(*) FROM holds", (), |r| r.get(0))?))
            .await
            .unwrap()
    };
    let (held, paused) = (holds(store.clone()).await, Instant::now());
    let mut released = 0;
    while released == 0 && paused.elapsed() < MS(70_000) {
        tokio::time::sleep(MS(500)).await;
        released = store.release_lost().await.unwrap();
    }
    let after = paused.elapsed();
    let left = holds(store.clone()).await;
    let rows = store.read(blance_store::leases::all).await.unwrap();
    println!(
        "paused with the lock {with_lock} of 40 times; {held} holds, {released} released after {after:?}, {left} left, {} leases",
        rows.len()
    );
    worker.signal("-CONT");
    let resumed = Instant::now();
    let mut wrongly = 0;
    while resumed.elapsed() < MS(2_000) {
        wrongly += store.release_lost().await.unwrap();
        tokio::time::sleep(MS(5)).await;
    }
    let is_back = store.read(blance_store::leases::all).await.unwrap().iter().any(|l| l.instance == name);
    let told = worker.kill();
    let sum = |i: usize, kind: &str| -> i64 {
        told.iter().filter(|l| l.starts_with(kind)).filter_map(|l| l.split(' ').nth(i)?.parse::<i64>().ok()).sum()
    };
    let late = i64::try_from(told.iter().filter(|l| l.starts_with("Late")).count()).unwrap();
    let told_cost = sum(1, "Closed") + sum(1, "Late");
    let (cost, violations): (i64, _) = store
        .read(|c| {
            Ok::<_, StoreError>((c.query_row("SELECT sum(cost) FROM requests", (), |r| r.get(0))?, ledger::check(c)?))
        })
        .await
        .unwrap();
    println!(
        "late {late}, released after it was back {wrongly}, lease is back {is_back}, told {told_cost}, stored {cost}"
    );
    assert!(violations.is_empty(), "{violations:#?}");
    // Only answers that were printed count as told; the kill may cut off the last ones.
    assert!(cost >= told_cost && cost - told_cost <= 16 * 7_000_000, "{cost} {told_cost}");
    assert!(late == held && is_back && wrongly == 0, "late {late} held {held} back {is_back} wrongly {wrongly}");
}

fn journal(store: &Store) -> Arc<Mutex<Vec<Closed>>> {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let journal = lines.clone();
    store.on_closed(move |closed| journal.lock().unwrap().extend_from_slice(closed));
    lines
}

/// The key was deleted, and the server died before the line was in the journal. The next one writes it.
#[tokio::test(flavor = "multi_thread")]
async fn security_10_a_line_that_a_killed_server_did_not_write_is_written_by_the_next_one() {
    let db = Db::shop().await;
    let key: String = db.one("SELECT public_id FROM api_keys WHERE id = 1").await;
    let mut worker = Worker::start("close a key", &db.path);
    worker.wait_for("committed");
    worker.kill();
    assert_eq!(db.one::<String>("SELECT state FROM api_keys WHERE id = 1").await, "deleted");
    db.store.close().await.unwrap();
    let next = db.second();
    let lines = journal(&next.store);
    eventually("the line is there", async || !lines.lock().unwrap().is_empty()).await;
    eventually("its row is gone", async || next.one::<i64>("SELECT count(*) FROM journal_lines").await == 0).await;
    let lines = lines.lock().unwrap().clone();
    assert_eq!(lines.iter().map(|l| (l.kind, l.id.as_str())).collect::<Vec<_>>(), [(ClosedKind::KeyDeleted, &*key)]);
}

/// `blance-server switch set` on the host has no journal. The server that runs writes its line.
#[tokio::test(flavor = "multi_thread")]
async fn security_10_a_line_of_a_host_command_is_written_by_the_running_server() {
    let db = Db::shop().await;
    let lines = journal(&db.store);
    let command = Store::open_existing(&db.path, options(&db.clock)).unwrap();
    command.write(|tx| ledger::close_key(tx, KeyId(1), StateBy::Operator, None)).await.unwrap();
    command.close().await.unwrap();
    eventually("the line is there", async || !lines.lock().unwrap().is_empty()).await;
    eventually("its row is gone", async || db.one::<i64>("SELECT count(*) FROM journal_lines").await == 0).await;
    assert_eq!(lines.lock().unwrap().len(), 1, "once");
}

/// The disk of the journal is full for a while.
#[tokio::test(flavor = "multi_thread")]
async fn security_10_a_journal_that_cannot_be_written_is_tried_again_and_the_operators_hear_of_it() {
    let db = Db::shop().await;
    let state = Arc::new(Mutex::new((0, Vec::new())));
    let journal = state.clone();
    db.store.on_closed(move |lines| {
        let turn = {
            let mut state = journal.lock().unwrap();
            state.0 += 1;
            state.0
        };
        match turn {
            1 => return Err("no space left"),
            2 => panic!("something else"),
            _ => journal.lock().unwrap().1.extend_from_slice(lines),
        }
        Ok(())
    });
    assert!(db.write(|tx| ledger::close_key(tx, KeyId(1), StateBy::Customer, None)).await, "the key is closed anyway");
    let alerts = "SELECT count(*) FROM outbox WHERE dedupe_key LIKE 'journal:%'";
    eventually("the operators are told", async || db.one::<i64>(alerts).await == 1).await;
    eventually("the line is there", async || !state.lock().unwrap().1.is_empty()).await;
    db.store.close().await.unwrap();
    let left: i64 = db.second().one("SELECT count(*) FROM journal_lines").await;
    assert_eq!((left, state.lock().unwrap().0), (0, 3));
}

/// A copy that was cut off must not lie there under its final name.
async fn kill_while_it_copies(times: usize, rows: u32) {
    let folder = on_disk();
    let path = folder.path().join("blance.db");
    let store = open(&path);
    store
        .write(move |tx| {
            shop(tx)?;
            tx.execute_batch(&format!(
                "CREATE TABLE big (b); WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {rows})
                 INSERT INTO big SELECT randomblob(2000) FROM n",
            ))?;
            Ok::<_, StoreError>(())
        })
        .await
        .unwrap();
    let copy = path.with_extension("copy");
    let mut torn = Vec::new();
    for _ in 0..times {
        let _ = std::fs::remove_file(&copy);
        let mut worker = Worker::start("copy", &path);
        worker.wait_for("copying");
        std::thread::sleep(MS(random(u64::from(rows) / 240)));
        worker.kill();
        if let Ok(file) = std::fs::metadata(&copy) {
            let found = inspect(&copy, SystemClock.now()).map(|i| i.is_good()).map_err(|e| e.to_string());
            // It may have been done just before.
            if found != Ok(true) {
                torn.push((file.len(), found));
            }
        }
    }
    assert!(torn.is_empty(), "these lie under their final name although they were cut off: {torn:?}");
    // What a killed one has left is not in the way, and it does not stay.
    let _ = std::fs::remove_file(&copy);
    store.backup_into(&copy).await.unwrap();
    let names: Vec<_> = std::fs::read_dir(folder.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert!(names.iter().all(|name| !name.to_string_lossy().contains(".part")), "{names:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_copy_that_was_cut_off_never_has_its_final_name() {
    kill_while_it_copies(3, 12_000).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes a minute"]
async fn a_large_copy_that_was_cut_off_never_has_its_final_name() {
    kill_while_it_copies(12, 60_000).await;
}

struct Small(tempfile::TempDir);

impl Small {
    fn mount(size: &str) -> Self {
        let folder = on_disk();
        let done = Command::new("mount")
            .args(["-t", "tmpfs", "-o", &format!("size={size}"), "tmpfs"])
            .arg(folder.path())
            .status();
        assert!(done.unwrap().success());
        Self(folder)
    }

    fn fill(&self) -> PathBuf {
        let filler = self.0.path().join("filler");
        let mut file = std::fs::File::create(&filler).unwrap();
        while std::io::Write::write(&mut file, &[1; 4096]).is_ok_and(|n| n > 0) {}
        filler
    }
}

impl Drop for Small {
    fn drop(&mut self) {
        let _ = Command::new("umount").arg("-l").arg(self.0.path()).status();
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs root to mount a small disk"]
async fn rule_5_nothing_is_lost_on_a_full_disk_with_two_servers_and_a_kill() {
    let small = Small::mount("40m");
    let path = small.0.path().join("blance.db");
    let store = rich_shop(&path).await;
    store.go_live("blue").await.unwrap();
    let other = open(&path);
    let mut running = Vec::new();
    for n in 0..400 {
        let store = if n % 2 == 0 { &store } else { &other };
        let Admitted::Running(r) = store.reserve(store.slot().unwrap(), want(output(100))).await.unwrap() else {
            panic!()
        };
        running.push(r);
    }
    assert!(store.checkpoint().await.unwrap(), "the log is empty, every commit needs new room");
    let filler = small.fill();
    let settling: Vec<_> = running
        .into_iter()
        .map(|r| {
            let settle = used(r.request, 60);
            r.settle(settle)
        })
        .collect();
    let (mut ok, mut failed, mut slowest) = (0, 0, Duration::ZERO);
    for n in 0..300 {
        let begun = Instant::now();
        let done = store.write(move |tx| blance_store::jobs::minute(tx, Ms::new(n * 60_000), &[("x", 1)])).await;
        if done.is_ok() {
            ok += 1;
        } else {
            failed += 1;
        }
        slowest = slowest.max(begun.elapsed());
    }
    let balance = store.read(|c| ledger::wallet(c, UserId(1))).await.unwrap().balance;
    println!(
        "full: {ok} writes ok, {failed} failed, slowest {slowest:?}; unsettled {} + {}; reads answer {balance:?}",
        store.unsettled(),
        other.unsettled()
    );
    let third = Store::open(&path, system());
    println!("another start on the full disk: {:?}", third.as_ref().map(|_| "works").map_err(ToString::to_string));
    drop(third);
    std::fs::remove_file(filler).unwrap();
    let begun = Instant::now();
    for settled in settling {
        assert_eq!(settled.await.unwrap().cost, RP(60));
    }
    println!("all settled {:?} after there was room", begun.elapsed());
    let violations = store.read(ledger::check).await.unwrap();
    assert!(violations.is_empty(), "{violations:?}");
    let balance = store.read(|c| ledger::wallet(c, UserId(1))).await.unwrap().balance;
    assert_eq!(balance, RP(500_100_000 - 24_000));

    // The same with a server that is killed while the disk is full, and one that starts on the full disk.
    let mut worker = Worker::start("sell and tell", &path);
    worker.wait_for("live");
    tokio::time::sleep(MS(500)).await;
    let _ = store.checkpoint().await;
    let filler = small.fill();
    tokio::time::sleep(MS(500)).await;
    let told = worker.kill();
    store.close().await.unwrap_or_else(|e| println!("close on the full disk: {e}"));
    other.close().await.unwrap_or_else(|e| println!("close on the full disk: {e}"));
    let first = Store::open(&path, system());
    println!("the first start on the full disk: {:?}", first.as_ref().map(|_| "works").map_err(ToString::to_string));
    drop(first);
    std::fs::remove_file(filler).unwrap();
    let store = open(&path);
    store.release_lost().await.unwrap();
    let found = inspect(&path, SystemClock.now()).unwrap();
    assert!(found.is_good(), "{found:?}");
    let told = told.iter().filter(|line| line.starts_with("Closed")).count();
    let ok: i64 = store
        .read(|c| {
            Ok::<_, StoreError>(c.query_row("SELECT count(*) FROM requests WHERE state = 'ok'", (), |r| r.get(0))?)
        })
        .await
        .unwrap();
    println!("worker was told {told}, stored {}", ok - 400);
    assert!(ok - 400 >= i64::try_from(told).unwrap());
}
