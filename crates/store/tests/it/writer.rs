//! The rules of the writer (00-overview.md 4).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use blance_common::{Id, UserId};
use blance_shapes::Live;
use blance_store::ledger::Outcome;
use blance_store::{Admitted, Store, StoreError};
use rusqlite::Connection;

use crate::common::*;
use crate::gate::{Gate, queued};
use crate::recorder::Recorded;

pub async fn setup(store: &Store) {
    store.write(|tx| Ok::<_, StoreError>(tx.execute_batch("CREATE TABLE t (n INTEGER) STRICT")?)).await.unwrap();
}

pub fn insert(store: &Store, n: i64) -> tokio::task::JoinHandle<Result<(), StoreError>> {
    tokio::spawn(store.write(move |tx| {
        tx.execute("INSERT INTO t VALUES (?1)", [n])?;
        Ok(())
    }))
}

/// What anybody else can see: only what has been committed.
pub fn outside(db: &Db) -> Vec<i64> {
    let c = Connection::open(&db.path).unwrap();
    let mut statement = c.prepare("SELECT n FROM t ORDER BY n").unwrap();
    statement.query_map((), |r| r.get(0)).unwrap().map(Result::unwrap).collect()
}

/// Lets tasks that were just spawned reach their first await point.
#[tokio::test]
async fn rule_1_two_servers_that_read_and_then_write_never_lose_a_change() {
    let one = Db::empty();
    setup(&one.store).await;
    insert(&one.store, 0).await.unwrap().unwrap();
    let two = one.second();
    let tasks: Vec<_> = (0..400)
        .map(|n| {
            let store = if n % 2 == 0 { one.store.clone() } else { two.store.clone() };
            tokio::spawn(store.write(|tx| {
                let n: i64 = tx.query_row("SELECT n FROM t", (), |r| r.get(0))?;
                tx.execute("UPDATE t SET n = ?1", [n + 1])?;
                Ok::<_, StoreError>(())
            }))
        })
        .collect();
    for task in tasks {
        task.await.unwrap().unwrap();
    }
    assert_eq!(outside(&one), [400]);
}

#[tokio::test]
async fn rule_2_a_closure_that_fails_or_panics_leaves_its_neighbours_committed() {
    let db = Db::empty();
    setup(&db.store).await;
    let gate = Gate::shut(&db.store).reached().await;
    let good = insert(&db.store, 1);
    let bad = tokio::spawn(db.store.write(|tx| {
        tx.execute("INSERT INTO t VALUES (100)", ())?;
        Err::<(), _>(StoreError::Refused("changed its mind"))
    }));
    let worse = tokio::spawn(db.store.write(|tx| {
        tx.execute("INSERT INTO t VALUES (200)", ())?;
        let mut half = tx.prepare_cached("SELECT n FROM t")?;
        let _still_open = half.query(())?;
        if tx.now().get() > 0 {
            // A panic without its message: with RUST_BACKTRACE=1, as at GitHub, writing the stack takes longer than a
            // batch may last, and the next closure would get a transaction of its own.
            std::panic::resume_unwind(Box::new("a mistake in a feature"));
        }
        Ok::<_, StoreError>(())
    }));
    let path = db.path.clone();
    let last = tokio::spawn(db.store.write(move |tx| {
        tx.execute("INSERT INTO t VALUES (2)", ())?;
        // All of them share this transaction: nobody outside sees the first one yet.
        let seen: i64 = Connection::open(path).unwrap().query_row("SELECT count(*) FROM t", (), |r| r.get(0))?;
        Ok::<_, StoreError>(seen)
    }));
    queued(&db.store, 4).await;
    gate.send(()).unwrap();
    good.await.unwrap().unwrap();
    assert!(matches!(bad.await.unwrap(), Err(StoreError::Refused(_))));
    assert!(matches!(worse.await.unwrap(), Err(StoreError::Panicked)));
    assert_eq!(last.await.unwrap().unwrap(), 0);
    assert_eq!(outside(&db), [1, 2]);
    insert(&db.store, 3).await.unwrap().unwrap();
}

#[tokio::test]
async fn rule_3_nothing_goes_out_before_the_commit() {
    let db = Db::shop().await;
    setup(&db.store).await;
    let mut live = db.store.live().of(UserId(1));
    let closed = Arc::new(AtomicUsize::new(0));
    let count = closed.clone();
    db.store.on_closed(move |lines| {
        count.fetch_add(lines.len(), Ordering::SeqCst);
    });
    let before = Gate::shut(&db.store).reached().await;
    let first = tokio::spawn(db.store.write(|tx| {
        tx.execute("INSERT INTO t VALUES (1)", ())?;
        tx.emit(UserId(1), Live::Resync);
        tx.closed(blance_store::journal::ClosedKind::KeyDeleted, "key_x");
        Ok::<_, StoreError>(())
    }));
    queued(&db.store, 1).await;
    let behind = Gate::shut(&db.store);
    queued(&db.store, 2).await;
    before.send(()).unwrap();
    let behind = behind.reached().await;
    // The closure has run, and its batch has not committed yet: neither answer nor event nor journal line is out.
    assert!(tokio::time::timeout(Duration::from_millis(50), live.next()).await.is_err());
    assert!(!first.is_finished() && outside(&db).is_empty());
    assert_eq!(closed.load(Ordering::SeqCst), 0);
    behind.send(()).unwrap();
    first.await.unwrap().unwrap();
    // Whoever has the answer finds the rest done.
    assert_eq!((outside(&db), closed.load(Ordering::SeqCst)), (vec![1], 1));
    assert_eq!(*live.next().await.unwrap(), Live::Resync);
}

#[tokio::test]
async fn rule_3_when_the_commit_fails_everybody_in_it_gets_an_error_and_settlements_are_repeated() {
    let db = Db::shop().await;
    setup(&db.store).await;
    let slot = db.store.slot().unwrap();
    let Admitted::Running(running) = db.store.reserve(slot, want(output(500))).await.unwrap() else { panic!() };
    let mut live = db.store.live().of(UserId(1));

    let gate = Gate::shut(&db.store).reached().await;
    let neighbour = insert(&db.store, 1);
    let refused = tokio::spawn(db.store.write(|_| Err::<(), _>(StoreError::Refused("on what a neighbour did"))));
    queued(&db.store, 2).await;
    let settling = running.settle(used(running_id(&db).await, 120));
    // The commit itself fails: a rule that SQLite checks only there is broken.
    let broken = tokio::spawn(db.store.write(|tx| {
        tx.execute_batch(
            "PRAGMA defer_foreign_keys = ON; INSERT INTO notes (user_id, at, text) VALUES (99, 0, 'who')",
        )?;
        Ok::<_, StoreError>(())
    }));
    queued(&db.store, 4).await;
    gate.send(()).unwrap();
    for lost in [neighbour, refused, broken] {
        let error = lost.await.unwrap().unwrap_err();
        assert!(error.constraint().is_some_and(|text| text.contains("FOREIGN KEY")), "{error:?}");
    }
    assert!(outside(&db).is_empty());
    let settled = settling.await.unwrap();
    assert_eq!((settled.outcome, settled.cost), (Outcome::Closed, RP(120)));
    let Live::Settled { request } = &*live.next().await.unwrap() else { panic!() };
    assert_eq!(request.cost_idr_micro, RP(120), "one event, from the commit that worked");
    db.is_sound().await;
}

async fn running_id(db: &Db) -> blance_common::RequestId {
    db.one("SELECT max(id) FROM requests").await
}

#[tokio::test]
async fn rule_4_what_waits_shares_a_commit_and_at_most_256_do() {
    let recorded = Recorded::install();
    let db = Db::empty();
    setup(&db.store).await;
    let gate = Gate::shut(&db.store).reached().await;
    let tasks: Vec<_> = (0..700).map(|n| insert(&db.store, n)).collect();
    queued(&db.store, 700).await;
    recorded.take("db_ops_per_commit");
    gate.send(()).unwrap();
    for task in tasks {
        task.await.unwrap().unwrap();
    }
    let batches = recorded.take("db_ops_per_commit");
    // One more: the closure at the gate.
    assert!((batches.iter().sum::<f64>() - 701.0).abs() < 0.1, "{batches:?}");
    assert!(batches.iter().all(|n| *n <= 256.0), "{batches:?}");
    assert!(batches.len() < 40, "they did not wait for each other: {batches:?}");
    // A lone caller waits for nobody: one closure, one commit.
    insert(&db.store, 1).await.unwrap().unwrap();
    assert_eq!(recorded.take("db_ops_per_commit"), [1.0]);
    // Making the table, the batches, the lone one.
    assert_eq!(recorded.take("db_commit_seconds").len(), 1 + batches.len() + 1);
}

/// A full disk: SQLite takes back the whole transaction by itself, also what the neighbours did.
#[tokio::test]
async fn rule_5_settlements_survive_a_full_disk() {
    let db = Db::shop().await;
    setup(&db.store).await;
    let mut running = Vec::new();
    for _ in 0..20 {
        let slot = db.store.slot().unwrap();
        match db.store.reserve(slot, want(output(100))).await.unwrap() {
            Admitted::Running(request) => running.push(request),
            Admitted::Refused(refusal) => panic!("{refusal:?}"),
        }
    }
    let pages = async |more: i64| {
        db.write(move |tx| {
            let now: i64 = tx.query_row("PRAGMA page_count", (), |r| r.get(0))?;
            Ok(tx.query_row(&format!("PRAGMA max_page_count = {}", now + more), (), |r| r.get::<_, i64>(0))?)
        })
        .await
    };
    pages(0).await;
    let blob = tokio::spawn(db.store.write(|tx| {
        tx.execute_batch("CREATE TABLE big (b); INSERT INTO big VALUES (zeroblob(3000000))")?;
        Ok::<_, StoreError>(())
    }));
    let settling: Vec<_> = running
        .into_iter()
        .map(|request| {
            let settle = used(request.request, 60);
            request.settle(settle)
        })
        .collect();
    assert!(blob.await.unwrap().is_err());
    // Other work goes on being answered, with an error or not, but never with silence.
    let _ = insert(&db.store, 1).await.unwrap();
    pages(100_000).await;
    for settled in settling {
        assert_eq!(settled.await.unwrap().cost, RP(60));
    }
    assert_eq!(db.wallet().await.balance, RP(100_000 - 20 * 60));
    assert_eq!(db.store.unsettled(), 0);
    db.is_sound().await;
}

#[tokio::test]
async fn rule_5_a_settlement_waits_while_somebody_else_holds_the_lock_too_long() {
    let db = Db::shop().await;
    let slot = db.store.slot().unwrap();
    let Admitted::Running(running) = db.store.reserve(slot, want(output(500))).await.unwrap() else { panic!() };
    let other = Connection::open(&db.path).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let settle = used(running.request, 70);
    let settling = running.settle(settle);
    let refused = db.store.write(|tx| Ok::<_, StoreError>(tx.execute("DELETE FROM signals", ())?)).await;
    assert!(matches!(refused, Err(StoreError::Busy)), "{refused:?}");
    other.execute_batch("ROLLBACK").unwrap();
    assert_eq!(settling.await.unwrap().cost, RP(70));
    db.is_sound().await;
}

#[tokio::test]
async fn rule_7_the_writer_leaves_a_gap_while_another_server_is_alive() {
    let db = Db::empty();
    setup(&db.store).await;
    let time = async || {
        let start = Instant::now();
        for n in 0..100 {
            insert(&db.store, n).await.unwrap().unwrap();
        }
        start.elapsed()
    };
    let alone = time().await;
    let other = db.second();
    other.store.go_live("green").await.unwrap();
    eventually("the other server is noticed", async || db.store.servers().iter().any(|(_, alive)| *alive)).await;
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    let together = time().await;
    assert!(together >= Duration::from_millis(100), "{together:?}, alone {alone:?}");
}

#[tokio::test]
async fn a_closure_that_ends_the_transaction_itself_is_noticed_and_the_writer_goes_on() {
    let db = Db::empty();
    setup(&db.store).await;
    let gate = Gate::shut(&db.store).reached().await;
    let neighbour = insert(&db.store, 1);
    queued(&db.store, 1).await;
    let rogue = tokio::spawn(db.store.write(|tx| Ok::<_, StoreError>(tx.execute_batch("ROLLBACK")?)));
    queued(&db.store, 2).await;
    gate.send(()).unwrap();
    assert!(neighbour.await.unwrap().is_err(), "its change is gone, so it must not be told that it was stored");
    assert!(rogue.await.unwrap().is_err());
    assert!(outside(&db).is_empty());
    insert(&db.store, 2).await.unwrap().unwrap();
    assert_eq!(outside(&db), [2]);
}

#[tokio::test]
async fn a_part_that_fails_can_be_taken_back_alone() {
    let db = Db::shop().await;
    setup(&db.store).await;
    let mut live = db.store.live().of(UserId(1));
    db.write(|tx| {
        tx.execute("INSERT INTO t VALUES (1)", ())?;
        let part = tx.attempt(|tx| {
            tx.execute("INSERT INTO t VALUES (2)", ())?;
            tx.emit(UserId(1), Live::Resync);
            tx.execute("INSERT INTO nowhere VALUES (1)", ())?;
            Ok::<_, StoreError>(())
        })?;
        assert!(part.is_err());
        let part = tx.attempt(|tx| Ok::<_, StoreError>(tx.execute("INSERT INTO t VALUES (3)", ())?))?;
        assert_eq!(part.unwrap(), 1);
        tx.emit(UserId(1), Live::Balance { balance: blance_store::facts::balance(tx, UserId(1))? });
        Ok(())
    })
    .await;
    assert_eq!(outside(&db), [1, 3]);
    assert!(matches!(&*live.next().await.unwrap(), Live::Balance { .. }), "the event of the failed part is gone");
}

#[tokio::test]
async fn the_time_stands_still_inside_a_closure() {
    let db = Db::empty();
    let clock = db.clock.clone();
    let (first, second) = db
        .write(move |tx| {
            let first = tx.now();
            clock.advance(MINUTE);
            Ok((first, tx.now()))
        })
        .await;
    assert_eq!(first, second);
    assert_eq!(db.write(|tx| Ok(tx.now())).await, first.plus(MINUTE));
}

#[tokio::test]
async fn a_caller_that_goes_away_stops_nothing() {
    let db = Db::empty();
    setup(&db.store).await;
    let gate = Gate::shut(&db.store).reached().await;
    let waiting = insert(&db.store, 1);
    queued(&db.store, 1).await;
    waiting.abort();
    // This one never began: its future was made and dropped.
    drop(db.store.write(|tx| Ok::<_, StoreError>(tx.execute("INSERT INTO t VALUES (9)", ())?)));
    gate.send(()).unwrap();
    insert(&db.store, 2).await.unwrap().unwrap();
    assert_eq!(outside(&db), [1, 2]);
}

#[tokio::test]
async fn the_queue_is_bounded_and_the_rest_waits_outside() {
    let db = Db::empty();
    setup(&db.store).await;
    let gate = Gate::shut(&db.store).reached().await;
    let tasks: Vec<_> = (0..1_500).map(|n| insert(&db.store, n)).collect();
    queued(&db.store, 1_024).await;
    for _ in 0..100 {
        tokio::task::yield_now().await;
    }
    assert_eq!(db.store.queue_length(), 1_024);
    // Settlements have a place of their own.
    assert!(db.store.slot().is_some());
    gate.send(()).unwrap();
    for task in tasks {
        task.await.unwrap().unwrap();
    }
    assert_eq!(outside(&db).len(), 1_500);
}

#[tokio::test]
async fn every_running_request_has_a_place_for_its_settlement() {
    let db = Db::empty();
    let slots: Vec<_> = std::iter::from_fn(|| db.store.slot()).collect();
    assert_eq!(slots.len(), 8_192);
    assert!(db.store.slot().is_none(), "answer 503 then");
    drop(slots);
    assert!(db.store.slot().is_some());
}

#[tokio::test]
async fn a_settlement_for_a_request_that_never_was_does_not_block_anything() {
    let db = Db::shop().await;
    let settling = db.store.slot().unwrap().settle(used(blance_common::RequestId(77), 1));
    assert_eq!(settling.await, None);
    assert_eq!(db.store.unsettled(), 0);
    db.store.close().await.unwrap();
}

#[tokio::test]
async fn closing_answers_everything_that_is_queued_and_stores_every_settlement() {
    let db = Db::shop().await;
    setup(&db.store).await;
    let mut settling = Vec::new();
    for _ in 0..50 {
        let slot = db.store.slot().unwrap();
        let Admitted::Running(running) = db.store.reserve(slot, want(output(100))).await.unwrap() else { panic!() };
        settling.push(running);
    }
    let mut live = db.store.live().of(UserId(1));
    let gate = Gate::shut(&db.store).reached().await;
    let writes: Vec<_> = (0..200).map(|n| insert(&db.store, n)).collect();
    queued(&db.store, 200).await;
    let settling: Vec<_> = settling
        .into_iter()
        .map(|running| {
            let settle = used(running.request, 10);
            running.settle(settle)
        })
        .collect();
    let (first, second) = (db.store.clone(), db.store.clone());
    let closing = tokio::spawn(async move { first.close().await });
    eventually("closing has begun", async || db.store.slot().is_none()).await;
    gate.send(()).unwrap();
    for write in writes {
        write.await.unwrap().unwrap();
    }
    for settled in settling {
        assert_eq!(settled.await.unwrap().cost, RP(10));
    }
    closing.await.unwrap().unwrap();
    second.close().await.unwrap();
    // The last connection has moved the log into the file and removed it.
    assert!(!db.path.with_extension("db-wal").exists());
    assert_eq!(outside(&db).len(), 200);
    // Streams were sent away, and whatever comes now is told so.
    assert_eq!(*live.next().await.unwrap(), Live::Resync);
    assert!(live.next().await.is_none());
    let write = db.store.write(|_| Ok::<_, StoreError>(())).await;
    let read = db.store.read(|_| Ok::<_, StoreError>(())).await;
    assert!(matches!((write, read), (Err(StoreError::Closed), Err(StoreError::Closed))));
    assert!(matches!(db.store.go_live("blue").await, Err(StoreError::Closed)));
    assert!(matches!(db.store.checkpoint().await, Err(StoreError::Closed)));

    let again = db.second();
    assert_eq!(again.wallet().await.balance, RP(100_000 - 500));
    again.is_sound().await;
}

#[tokio::test]
async fn a_store_that_is_dropped_still_stores_what_was_handed_over() {
    let db = Db::shop().await;
    let slot = db.store.slot().unwrap();
    let Admitted::Running(running) = db.store.reserve(slot, want(output(100))).await.unwrap() else { panic!() };
    let settle = used(running.request, 30);
    let settling = running.settle(settle);
    let Db { store, clock, path, folder } = db;
    drop(store);
    assert_eq!(settling.await.unwrap().cost, RP(30));
    let db = Db { store: Store::open(&path, options(&clock)).unwrap(), clock, path, folder };
    assert_eq!(db.wallet().await.balance, RP(99_970));
}

#[tokio::test]
async fn a_read_sees_one_moment_and_can_change_nothing() {
    let db = Db::empty();
    setup(&db.store).await;
    insert(&db.store, 1).await.unwrap().unwrap();
    let ((go, wait), (tell, told)) = (channel::<()>(), channel::<()>());
    let reading = tokio::spawn(db.store.read(move |c| {
        let count = || c.query_row("SELECT count(*) FROM t", (), |r| r.get::<_, i64>(0));
        let before = count()?;
        tell.send(()).unwrap();
        wait.recv().unwrap();
        Ok::<_, StoreError>((before, count()?))
    }));
    tokio::task::spawn_blocking(move || told.recv().unwrap()).await.unwrap();
    insert(&db.store, 2).await.unwrap().unwrap();
    go.send(()).unwrap();
    assert_eq!(reading.await.unwrap().unwrap(), (1, 1));
    assert_eq!(db.one::<i64>("SELECT count(*) FROM t").await, 2);
    for sql in ["INSERT INTO t VALUES (3)", "DELETE FROM t", "PRAGMA user_version = 5"] {
        let result = db.store.read(move |c| Ok::<_, StoreError>(c.execute_batch(sql)?)).await;
        assert!(result.is_err(), "{sql}");
    }
    assert_eq!(outside(&db), [1, 2]);
}

#[tokio::test]
async fn a_read_that_panics_or_leaves_the_transaction_spoils_nothing() {
    let db = Db::empty();
    setup(&db.store).await;
    for _ in 0..20 {
        let panicked = db.store.read(|c| if c.now().get() > 0 { panic!("oh") } else { Ok::<(), StoreError>(()) }).await;
        assert!(matches!(panicked, Err(StoreError::Panicked)));
        db.store.read(|c| Ok::<_, StoreError>(c.execute_batch("COMMIT")?)).await.unwrap();
        // Whoever gets this connection next must not see an old moment for ever.
        db.store.read(|c| Ok::<_, StoreError>(c.execute_batch("COMMIT; BEGIN; SELECT * FROM t")?)).await.unwrap();
    }
    insert(&db.store, 1).await.unwrap().unwrap();
    assert_eq!(db.one::<i64>("SELECT count(*) FROM t").await, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn at_most_eight_reads_run_at_once() {
    let db = Db::empty();
    let (running, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(Mutex::new(0)));
    let tasks: Vec<_> = (0..40)
        .map(|_| {
            let (running, most) = (running.clone(), most.clone());
            tokio::spawn(db.store.read(move |_| {
                let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                let mut most = most.lock().unwrap();
                *most = now.max(*most);
                drop(most);
                std::thread::sleep(Duration::from_millis(5));
                running.fetch_sub(1, Ordering::SeqCst);
                Ok::<_, StoreError>(())
            }))
        })
        .collect();
    for task in tasks {
        task.await.unwrap().unwrap();
    }
    let most = *most.lock().unwrap();
    assert!((2..=8).contains(&most), "{most}");
}

/// The error type of a feature crate: whatever it wants, as long as it can carry ours.
#[tokio::test]
async fn closures_answer_with_their_own_errors() {
    #[derive(Debug)]
    enum SignUp {
        NameTaken,
        Store(StoreError),
    }
    impl From<StoreError> for SignUp {
        fn from(error: StoreError) -> Self {
            Self::Store(error)
        }
    }
    let db = Db::shop().await;
    let sign_up = async |name: &'static str| {
        db.store
            .write(move |tx| {
                let id = Id::<blance_common::Usr>::random();
                let sql = "INSERT INTO users (public_id, username, created_at) VALUES (?1, ?2, ?3)";
                match tx.execute(sql, (id, name, tx.now())).map_err(StoreError::from) {
                    Err(error) if error.is_duplicate("users.username") => Err(SignUp::NameTaken),
                    other => Ok(other?),
                }
            })
            .await
    };
    assert_eq!(sign_up("dewi").await.unwrap(), 1);
    assert!(matches!(sign_up("dewi").await, Err(SignUp::NameTaken)));
    // Another rule: a name with a capital letter.
    let error = sign_up("Dewi").await;
    assert!(matches!(&error, Err(SignUp::Store(e)) if e.constraint().is_some() && !e.is_duplicate("users.username")));
    assert_eq!(StoreError::Busy.constraint(), None);
}

/// Somebody holds the write lock and does not give it back: how long does a caller wait for "busy"?
async fn refused_while_locked(callers: usize) -> Duration {
    let db = Db::shop().await;
    let lock = Connection::open(&db.path).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    let begun = Instant::now();
    let tasks: Vec<_> = (0..callers)
        .map(|_| {
            let write = db.store.write(|tx| blance_store::jobs::started(tx, "disk"));
            tokio::spawn(async move { (write.await.is_err(), begun.elapsed()) })
        })
        .collect();
    let mut times = Vec::new();
    for task in tasks {
        let (is_refused, time) = task.await.unwrap();
        assert!(is_refused);
        times.push(time);
    }
    times.into_iter().max().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn rule_1_a_lock_that_stays_taken_is_told_to_everybody_at_once() {
    let slowest = refused_while_locked(1_000).await;
    assert!(slowest < Duration::from_secs(7), "the last one waited {slowest:?}");
}

/// The queue has room for 1 024. Those who waited in front of it are turned away with the others, or in the next round.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes a minute"]
async fn rule_1_a_lock_that_stays_taken_is_told_to_those_in_front_of_the_queue_soon() {
    let slowest = refused_while_locked(1_500).await;
    assert!(slowest < Duration::from_secs(12), "the last one waited {slowest:?}");
}

fn insert_whenever(store: &Store, n: i64) -> tokio::task::JoinHandle<Result<(), StoreError>> {
    tokio::spawn(store.write_whenever(move |tx| {
        tx.execute("INSERT INTO t VALUES (?1)", [n])?;
        Ok(())
    }))
}

#[tokio::test(flavor = "multi_thread")]
async fn rule_4_what_is_not_urgent_shares_the_commit_of_the_next_one() {
    let db = Db::empty();
    setup(&db.store).await;
    // On a busy machine the others can come too late, so that it has its own commit already.
    for round in 1..=50 {
        let patient = insert_whenever(&db.store, round);
        // Long enough for a commit of its own, if it were urgent.
        tokio::time::sleep(Duration::from_millis(10)).await;
        let other = Connection::open(&db.path).unwrap();
        let urgent = db.store.write(move |tx| {
            let inside: i64 = tx.query_row("SELECT count(*) FROM t", (), |r| r.get(0))?;
            let outside: i64 = other.query_row("SELECT count(*) FROM t", (), |r| r.get(0))?;
            Ok::<_, StoreError>((inside, outside))
        });
        let (inside, outside) = urgent.await.unwrap();
        patient.await.unwrap().unwrap();
        if (inside, outside) == (round, round - 1) {
            return;
        }
    }
    panic!("it never waited for the next commit");
}

#[tokio::test(flavor = "multi_thread")]
async fn rule_4_what_is_not_urgent_gets_its_own_commit_when_nobody_comes() {
    let db = Db::empty();
    setup(&db.store).await;
    for round in 1..=5 {
        let begun = Instant::now();
        insert_whenever(&db.store, round).await.unwrap().unwrap();
        let took = begun.elapsed();
        assert_eq!(outside(&db).last(), Some(&round));
        // It has waited for others; a machine that is busy only makes it longer.
        assert!(took >= Duration::from_millis(50) && took < Duration::from_secs(5), "{took:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lock_that_stays_taken_is_told_to_what_was_not_urgent_too() {
    let db = Db::empty();
    setup(&db.store).await;
    let lock = Connection::open(&db.path).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert!(insert_whenever(&db.store, 1).await.unwrap().is_err());
    assert!(outside(&db).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn closing_stores_what_was_not_urgent() {
    let db = Db::empty();
    setup(&db.store).await;
    let mut patient = Box::pin(db.store.write_whenever(|tx| {
        tx.execute("INSERT INTO t VALUES (2)", ())?;
        Ok::<_, StoreError>(())
    }));
    // The first look puts it into the queue, so it is there before the store closes.
    std::future::poll_fn(|cx| std::task::Poll::Ready(patient.as_mut().poll(cx).is_pending())).await;
    db.store.close().await.unwrap();
    patient.await.unwrap();
    assert_eq!(outside(&db), [2]);
}
