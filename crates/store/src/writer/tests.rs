//! What the writer does when the database refuses. A test drives it by hand, one batch after the other.

use std::panic::Location;

use blance_common::RequestId;
use rusqlite::Connection;
use tokio::sync::oneshot;

use super::*;
use crate::common::*;
use crate::connect::{Role, connect, prepare};
use crate::ledger::{Admission, reserve};
use crate::queue::{Call, Queue};
use crate::settling::{Settling, Slot};
use crate::shared::Shared;
use crate::{Conn, Store};

type Result<T> = std::result::Result<T, StoreError>;

/// A second server on the file of a shop, whose writer stands still between two calls.
struct Bench {
    writer: Writer,
    queue: Arc<Queue>,
    /// Somebody else with the same file, who breaks things.
    outside: Connection,
    /// How many settlements it could not store.
    ended: watch::Receiver<Option<usize>>,
    _db: Db,
}

impl Bench {
    async fn new() -> Self {
        let db = Db::shop().await;
        let c = connect(&db.path, Role::Writer).unwrap();
        prepare(&c, Role::Writer).unwrap();
        let clock = Arc::new(db.clock.clone());
        let shared = Shared::new(&c, db.path.clone(), "bench".to_owned(), clock, masters()).unwrap();
        let length = Arc::default();
        let (queue, jobs) = Queue::new(Arc::clone(&length));
        let tx = Tx::new(Conn::new(c, Arc::new(shared))).unwrap();
        let outside = Connection::open(&db.path).unwrap();
        outside.execute_batch("CREATE TABLE t (n INTEGER) STRICT").unwrap();
        let (say, ended) = watch::channel(None);
        let mut writer = Writer::new(tx, jobs, length, say);
        // What waits together shares a batch, however busy the machine is.
        writer.longest = MINUTE_AWAY;
        Self { writer, queue: Arc::new(queue), outside, ended, _db: db }
    }

    fn reserve(&mut self) -> RequestId {
        self.writer.tx.run("BEGIN IMMEDIATE").unwrap();
        let Admission::Reserved(held) = reserve(&self.writer.tx, &want(output(100))).unwrap() else { panic!() };
        self.writer.tx.commit().unwrap();
        held.request
    }

    /// Reserves, and hands the settlement over.
    fn settling(&mut self) -> Settling {
        let request = self.reserve();
        Slot::take(&self.queue).unwrap().settle(used(request, 70))
    }

    /// Queues an ordinary closure that inserts a number.
    fn insert(&self, n: i64) -> oneshot::Receiver<Result<()>> {
        let (answer, result) = oneshot::channel();
        let closure = move |tx: &Tx| {
            tx.execute("INSERT INTO t VALUES (?1)", [n])?;
            Ok::<_, StoreError>(())
        };
        let call = Call { from: Location::caller(), closure, answer };
        assert!(self.queue.send(Job::Once(Box::new(call), None)).is_ok());
        result
    }

    /// One batch with everything that is queued and due.
    fn batch(&mut self) {
        for again in &mut self.writer.again {
            again.at = Instant::now();
        }
        let Next::Work(job) = self.writer.next() else { panic!("it wants to end") };
        self.writer.batch(job);
    }

    /// Every settlement fails from now on: alone, or together with everything in its transaction.
    fn break_settlements(&self, how: &str) {
        self.break_table("holds", "DELETE", how);
    }

    fn break_table(&self, table: &str, event: &str, how: &str) {
        let sql = format!("CREATE TRIGGER broken BEFORE {event} ON {table} BEGIN SELECT RAISE({how}, 'broken'); END");
        self.outside.execute_batch(&sql).unwrap();
    }

    fn repair(&self) {
        self.outside.execute_batch("DROP TRIGGER broken").unwrap();
    }

    fn one(&self, sql: &str) -> i64 {
        self.outside.query_row(sql, (), |r| r.get(0)).unwrap()
    }

    fn state(&self) -> String {
        self.outside.query_row("SELECT state FROM requests", (), |r| r.get(0)).unwrap()
    }
}

const MINUTE_AWAY: Duration = Duration::from_secs(60);

fn about() -> About {
    About { slot: "green".to_owned(), ..About::default() }
}

#[tokio::test]
async fn rule_5_a_settlement_that_fails_alone_is_tried_again_with_growing_pauses() {
    let mut bench = Bench::new().await;
    let settling = bench.settling();
    let neighbour = bench.insert(1);
    bench.break_settlements("ABORT");
    bench.batch();
    neighbour.await.unwrap().unwrap();
    assert_eq!(bench.one("SELECT count(*) FROM t"), 1, "the neighbour is stored");
    let mut pauses = Vec::new();
    for _ in 0..10 {
        let again = &bench.writer.again[0];
        pauses.push(again.at.saturating_duration_since(Instant::now()));
        bench.batch();
    }
    assert!(pauses[0] <= FIRST_PAUSE && pauses[9] > Duration::from_millis(900) && pauses[9] <= LONGEST_PAUSE);
    assert!(pauses.windows(2).all(|two| two[1] + Duration::from_millis(5) > two[0]), "{pauses:?}");
    assert_eq!((bench.writer.again[0].tries, bench.queue.unsettled().len()), (11, 1));
    bench.repair();
    bench.batch();
    assert_eq!(settling.await.unwrap().cost, RP(70));
    assert_eq!((bench.writer.again.len(), bench.queue.unsettled().len(), bench.state().as_str()), (0, 0, "ok"));
}

#[tokio::test]
async fn rule_5_when_the_whole_transaction_is_gone_nobody_is_told_that_it_was_stored() {
    let mut bench = Bench::new().await;
    let before = bench.insert(1);
    let settling = bench.settling();
    let behind = bench.insert(2);
    bench.break_settlements("ROLLBACK");
    bench.batch();
    assert!(before.await.unwrap().is_err(), "its change went away with the transaction");
    assert_eq!(bench.one("SELECT count(*) FROM t"), 0);
    assert_eq!(bench.writer.again.len(), 1);
    // The next batch begins with the settlement and breaks again, before it comes to anybody else.
    bench.batch();
    bench.repair();
    bench.batch();
    behind.await.unwrap().unwrap();
    assert_eq!(settling.await.unwrap().cost, RP(70));
    assert_eq!(bench.one("SELECT sum(n) FROM t"), 2);
}

#[tokio::test]
async fn rule_5_several_settlements_wait_together_and_all_come_through() {
    let mut bench = Bench::new().await;
    let settling: Vec<_> = (0..5).map(|_| bench.settling()).collect();
    bench.break_settlements("ROLLBACK");
    for _ in 0..3 {
        bench.batch();
    }
    bench.repair();
    while !bench.writer.again.is_empty() || bench.queue.length() > 0 {
        bench.batch();
    }
    for settled in settling {
        assert_eq!(settled.await.unwrap().cost, RP(70));
    }
    assert_eq!(bench.one("SELECT count(*) FROM holds"), 0);
}

#[tokio::test]
async fn money_3_3_a_lease_that_could_not_be_renewed_is_due_again_soon() {
    let mut bench = Bench::new().await;
    bench.writer.first_beat(about()).unwrap();
    let until = |bench: &Bench| bench.one("SELECT until FROM leases WHERE holder = 'bench'");
    let first = until(&bench);
    let due_in = |bench: &Bench| bench.writer.beat.as_ref().unwrap().at.saturating_duration_since(Instant::now());
    assert!(due_in(&bench) > Duration::from_secs(4));
    bench._db.clock.advance(MINUTE);

    for (how, neighbour_stays) in [("ABORT", true), ("ROLLBACK", false)] {
        bench.break_table("leases", "UPDATE", how);
        bench.writer.beat.as_mut().unwrap().at = Instant::now();
        // The beat comes first, then whoever waits. A job that was already taken when the beat broke everything is told so.
        let (taken, waiting) = (bench.insert(1), bench.insert(1));
        let first_job = bench.writer.waiting();
        bench.writer.batch(first_job);
        assert!(due_in(&bench) <= LONGEST_PAUSE);
        assert_eq!(until(&bench), first);
        bench.repair();
        if !neighbour_stays {
            assert_eq!(bench.one("SELECT count(*) FROM t"), 2, "nothing was stored behind anybody's back");
            bench.writer.beat.as_mut().unwrap().at = Instant::now() + MINUTE_AWAY;
            bench.batch();
        }
        assert_eq!(taken.await.unwrap().is_ok(), neighbour_stays);
        waiting.await.unwrap().unwrap();
    }
    assert_eq!(bench.one("SELECT count(*) FROM t"), 3);

    // The renewal works, but the commit that carries it does not.
    bench.writer.beat.as_mut().unwrap().at = Instant::now();
    let (answer, result) = oneshot::channel();
    let closure = |tx: &Tx| {
        tx.execute_batch(
            "PRAGMA defer_foreign_keys = ON; INSERT INTO notes (user_id, at, text) VALUES (99, 0, 'who')",
        )?;
        Ok::<_, StoreError>(())
    };
    let call = Call { from: Location::caller(), closure, answer };
    bench.writer.batch(Some(Job::Once(Box::new(call), None)));
    assert!(result.await.unwrap().is_err());
    assert_eq!(until(&bench), first);
    assert!(due_in(&bench) <= FIRST_PAUSE);
    bench.writer.beat.as_mut().unwrap().at = Instant::now();
    bench.writer.batch(None);
    assert_eq!(until(&bench), first + 60_000);
}

#[tokio::test]
async fn money_3_3_a_lease_that_keeps_failing_is_tried_again_with_growing_pauses_and_the_server_knows_it() {
    let mut bench = Bench::new().await;
    bench.writer.first_beat(about()).unwrap();
    bench.writer.lock_wait = Duration::ZERO;
    let is_failing = |bench: &Bench| bench.writer.tx.shared().is_failing.load(Ordering::Relaxed);
    assert!(!is_failing(&bench));
    bench.outside.execute_batch("BEGIN IMMEDIATE").unwrap();
    let mut pauses = Vec::new();
    for _ in 0..10 {
        bench.writer.beat.as_mut().unwrap().at = Instant::now();
        bench.writer.batch(None);
        pauses.push(bench.writer.beat.as_ref().unwrap().at.saturating_duration_since(Instant::now()));
    }
    assert!(pauses[0] <= FIRST_PAUSE && pauses[9] > Duration::from_millis(900) && pauses[9] <= LONGEST_PAUSE);
    assert!(is_failing(&bench));
    bench.outside.execute_batch("ROLLBACK").unwrap();
    bench.writer.beat.as_mut().unwrap().at = Instant::now();
    bench.writer.batch(None);
    assert!(is_failing(&bench), "one success is not the end of it");
    assert_eq!(bench.writer.beat.as_ref().unwrap().tries, 0);
}

#[tokio::test]
async fn rule_1_when_the_lock_stays_taken_callers_are_told_and_settlements_stay() {
    let mut bench = Bench::new().await;
    bench.writer.first_beat(about()).unwrap();
    bench.writer.lock_wait = Duration::ZERO;
    let (first, settling, second) = (bench.insert(1), bench.settling(), bench.insert(2));
    bench.outside.execute_batch("BEGIN IMMEDIATE").unwrap();
    bench.batch();
    for told in [first, second] {
        assert!(matches!(told.await.unwrap(), Err(StoreError::Busy)));
    }
    assert_eq!((bench.writer.again.len(), bench.queue.length()), (1, 0));
    bench.batch();
    bench.outside.execute_batch("ROLLBACK").unwrap();
    bench.batch();
    assert_eq!(settling.await.unwrap().cost, RP(70));
    assert!(bench.writer.tx.is_autocommit());
}

#[tokio::test]
async fn closing_tries_settlements_until_they_work() {
    let mut bench = Bench::new().await;
    let settling = bench.settling();
    bench.break_settlements("ABORT");
    bench.batch();
    let Bench { mut writer, outside, queue, mut ended, _db } = bench;
    writer.stop = Some(Instant::now() + Duration::from_secs(20));
    let writer = std::thread::spawn(move || writer.run());
    std::thread::sleep(Duration::from_millis(50));
    outside.execute_batch("DROP TRIGGER broken").unwrap();
    assert_eq!(*ended.wait_for(Option::is_some).await.unwrap(), Some(0));
    writer.join().unwrap();
    assert_eq!(settling.await.unwrap().cost, RP(70));
    assert!(queue.unsettled().is_empty());
}

#[tokio::test]
async fn closing_gives_settlements_up_in_the_end_and_says_how_many() {
    let mut bench = Bench::new().await;
    let settling = bench.settling();
    bench.break_settlements("ABORT");
    bench.batch();
    let Bench { mut writer, outside, ended, .. } = bench;
    writer.stop = Some(Instant::now());
    writer.run();
    assert_eq!((*ended.borrow(), settling.await), (Some(1), None));
    // The next server releases what it held.
    let held: i64 = outside.query_row("SELECT count(*) FROM holds", (), |r| r.get(0)).unwrap();
    assert_eq!(held, 1);
}

#[tokio::test]
async fn settlements_are_stored_although_every_handle_is_gone() {
    let mut bench = Bench::new().await;
    let settling = bench.settling();
    bench.break_settlements("ABORT");
    bench.batch();
    let Bench { writer, outside, queue, _db, .. } = bench;
    drop(queue);
    let writer = std::thread::spawn(move || writer.run());
    std::thread::sleep(Duration::from_millis(30));
    outside.execute_batch("DROP TRIGGER broken").unwrap();
    assert_eq!(settling.await.unwrap().cost, RP(70));
    writer.join().unwrap();
}

#[tokio::test]
async fn a_settlement_after_the_end_answers_that_it_was_not_stored() {
    let db = Db::shop().await;
    let slot = db.store.slot().unwrap();
    let admitted = db.store.reserve(slot, want(output(100))).await.unwrap();
    let crate::Admitted::Running(running) = admitted else { panic!() };
    assert!(format!("{running:?}").contains("Slot"));
    let idle = db.store.slot().unwrap();
    db.store.close().await.unwrap();
    let settle = used(running.request, 5);
    assert_eq!(running.settle(settle).await, None);
    drop(idle);
    // Its hold is still there for the next server to release.
    let next = Store::open(&db.path, options(&db.clock)).unwrap();
    assert_eq!(next.release_lost().await.unwrap(), 1);
}
