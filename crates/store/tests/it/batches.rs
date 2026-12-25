//! One closure of a batch takes the whole transaction with it: nobody may be told anything that is not on the disk.

use std::sync::{Arc, Mutex};

use blance_common::UserId;
use blance_store::journal::ClosedKind;
use blance_store::{StoreError, Tx, places, ring};
use blance_vault::Purpose;

use crate::common::*;
use crate::gate::{Gate, queued};
use crate::writer::{insert, outside, setup};

/// From now on the file cannot grow, as on a full disk.
fn fill_up(tx: &Tx) -> Result<(), StoreError> {
    let now: i64 = tx.query_row("PRAGMA page_count", (), |r| r.get(0))?;
    tx.query_row(&format!("PRAGMA max_page_count = {now}"), (), |r| r.get::<_, i64>(0))?;
    Ok(())
}

fn make_room(tx: &Tx) -> Result<(), StoreError> {
    tx.query_row("PRAGMA max_page_count = 1000000", (), |r| r.get::<_, i64>(0))?;
    Ok(())
}

/// An alert is written after the savepoint of its closure. When that takes the transaction with it, the next closures of
/// the batch must not run on their own.
#[tokio::test(flavor = "multi_thread")]
async fn rule_3_an_alert_that_ends_the_transaction_fails_the_whole_batch() {
    let db = Db::shop().await;
    db.sql("CREATE TABLE t (n INTEGER) STRICT").await;
    db.sql("INSERT INTO t VALUES (0)").await;
    let gate = Gate::shut(&db.store).reached().await;
    let first = tokio::spawn(db.store.write(|tx| {
        fill_up(tx)?;
        tx.execute("UPDATE t SET n = n + 1", ())?;
        tx.alert("too-large", "x".repeat(200_000));
        Ok::<_, StoreError>(())
    }));
    queued(&db.store, 1).await;
    let second = tokio::spawn(db.store.write(|tx| Ok::<_, StoreError>(tx.execute("UPDATE t SET n = n + 10", ())?)));
    queued(&db.store, 2).await;
    let third = tokio::spawn(db.store.write(|tx| Ok::<_, StoreError>(tx.execute("UPDATE t SET n = n + 100", ())?)));
    queued(&db.store, 3).await;
    gate.send(()).unwrap();
    let told = [first.await.unwrap().is_ok(), second.await.unwrap().is_ok(), third.await.unwrap().is_ok()];
    let n: i64 = db.one("SELECT n FROM t").await;
    let truth: i64 = told.iter().zip([1, 10, 100]).filter(|(ok, _)| **ok).map(|(_, n)| n).sum();
    assert_eq!(n, truth, "callers were told {told:?} and the table says {n}");
}

/// The same with a credit: told "failed", and the money is there. Who tries again adds it twice.
#[tokio::test(flavor = "multi_thread")]
async fn rule_3_a_credit_that_was_told_to_have_failed_is_not_there() {
    let db = Db::shop().await;
    let gate = Gate::shut(&db.store).reached().await;
    let first = tokio::spawn(db.store.write(|tx| {
        fill_up(tx)?;
        tx.alert("too-large", "x".repeat(200_000));
        Ok::<_, StoreError>(())
    }));
    queued(&db.store, 1).await;
    let credit = tokio::spawn(db.store.write(|tx| add_credit(tx, UserId(1), RP(5_000))));
    queued(&db.store, 2).await;
    gate.send(()).unwrap();
    let told = (first.await.unwrap().map_err(|e| e.to_string()), credit.await.unwrap().map_err(|e| e.to_string()));
    let balance = db.wallet().await.balance;
    assert!(told.1.is_ok() == (balance == RP(105_000)), "told {told:?}, balance {balance:?}");
}

/// A closure can overlook that its transaction is gone. What it does after that must not be stored on its own.
#[tokio::test]
async fn rule_3_nothing_is_stored_after_the_transaction_has_ended() {
    let db = Db::empty();
    setup(&db.store).await;
    let results = db.store.write(|tx| {
        fill_up(tx)?;
        assert!(tx.execute("INSERT INTO minutes (at, name, value) VALUES (1, ?1, 1)", ["x".repeat(200_000)]).is_err());
        make_room(tx)?;
        let alone = tx.execute("INSERT INTO t VALUES (1)", ()).is_err();
        let part = tx.attempt(|tx| Ok::<_, StoreError>(tx.execute("INSERT INTO t VALUES (2)", ())?)).is_err();
        let own = tx.execute_batch("BEGIN; INSERT INTO t VALUES (3); COMMIT").is_err();
        println!("a statement, a part, a transaction of its own were refused: {alone} {part} {own}");
        Ok::<_, StoreError>(())
    });
    assert!(results.await.is_err());
    let own = db.store.write(|tx| {
        tx.execute("INSERT INTO t VALUES (4)", ())?;
        let _ = tx.execute_batch("COMMIT");
        let _ = tx.execute("INSERT INTO t VALUES (5)", ());
        Ok::<_, StoreError>(())
    });
    assert!(own.await.is_err(), "only the writer ends a transaction");
    assert!(outside(&db).is_empty(), "{:?}", outside(&db));
    insert(&db.store, 6).await.unwrap().unwrap();
    assert_eq!(outside(&db), [6]);
}

/// A key ring that never was committed must not be used by anybody.
#[tokio::test(flavor = "multi_thread")]
async fn security_7_a_data_key_that_was_taken_back_seals_nothing() {
    // The three have to fall into one commit, and on a busy machine a batch can end before the last of them.
    for _ in 0..30 {
        if one_commit_with_a_new_key_is_lost().await {
            return;
        }
    }
    panic!("the three never fell into one commit");
}

/// Whether the new key was lost with its commit. In every case a customer who signs up afterwards can be read.
async fn one_commit_with_a_new_key_is_lost() -> bool {
    let db = Db::shop().await;
    let gate = Gate::shut(&db.store).reached().await;
    let rotate = tokio::spawn(db.store.write(|tx| ring::rotate(tx, Purpose::Customer)));
    queued(&db.store, 1).await;
    // What a sign-up does after a lookup by hash found nothing.
    let look = tokio::spawn(db.store.write(|tx| Ok::<_, StoreError>(tx.newer_vault(&tx.vault())?.is_some())));
    queued(&db.store, 2).await;
    let full = tokio::spawn(db.store.write(|tx| {
        fill_up(tx)?;
        let full = tx.execute("INSERT INTO minutes (at, name, value) VALUES (1, ?1, 1)", ["x".repeat(200_000)]);
        // The operator makes room at once.
        make_room(tx)?;
        full?;
        Ok::<_, StoreError>(())
    }));
    queued(&db.store, 3).await;
    gate.send(()).unwrap();
    let is_lost = rotate.await.unwrap().is_err() & look.await.unwrap().is_err();
    assert!(full.await.unwrap().is_err());
    let user = db.write(|tx| customer(tx, "sari")).await;
    db.store.close().await.unwrap();
    let again = db.second();
    let read = again
        .store
        .read(move |c| {
            let sealed: Vec<u8> = c.query_row("SELECT email_enc FROM users WHERE id = ?1", [user], |r| r.get(0))?;
            c.open_sealed_text(Purpose::Customer, &places::user_email(user), &sealed).map(|t| t.expose().clone())
        })
        .await;
    assert!(read.is_ok(), "the address of a new customer can never be read again: {read:?}");
    is_lost
}

/// Emits, closes, alerts and then fails, also inside a part, in random order: only what stayed is told.
#[tokio::test(flavor = "multi_thread")]
async fn rule_3_only_what_stays_is_told() {
    let db = Db::shop().await;
    db.sql("CREATE TABLE t (n INTEGER) STRICT").await;
    let closed = Arc::new(Mutex::new(Vec::new()));
    let seen = closed.clone();
    db.store.on_closed(move |lines| seen.lock().unwrap().extend(lines.iter().map(|l| l.id.parse::<i64>().unwrap())));
    let tasks: Vec<_> = (0..4_000i64)
        .map(|n| {
            tokio::spawn(db.store.write(move |tx| {
                let act = |tx: &Tx, n: i64| -> Result<(), StoreError> {
                    tx.execute("INSERT INTO t VALUES (?1)", [n])?;
                    tx.closed(ClosedKind::KeyPaused, n.to_string());
                    Ok(())
                };
                act(tx, n)?;
                let part = tx.attempt(|tx| {
                    act(tx, n + 100_000)?;
                    if n % 3 == 0 { Err(StoreError::Refused("the part")) } else { Ok(()) }
                })?;
                assert_eq!(part.is_err(), n % 3 == 0);
                assert!(n % 7 != 0, "a panic");
                if n % 5 == 0 { Err(StoreError::Refused("the whole")) } else { Ok(()) }
            }))
        })
        .collect();
    let mut ok = 0;
    for task in tasks {
        ok += usize::from(task.await.unwrap().is_ok());
    }
    let mut rows = db
        .read(|c| {
            let mut s = c.prepare("SELECT n FROM t")?;
            Ok(s.query_map((), |r| r.get::<_, i64>(0))?.collect::<Result<Vec<_>, _>>()?)
        })
        .await;
    let mut told = closed.lock().unwrap().clone();
    rows.sort_unstable();
    told.sort_unstable();
    assert_eq!(rows, told);
    assert_eq!(rows.iter().filter(|n| **n < 100_000).count(), ok);
}

/// What a transaction finds is its own until it has committed. Then everybody has it.
#[tokio::test]
async fn security_7_a_data_key_belongs_to_its_transaction_until_the_commit() {
    let db = Db::shop().await;
    let before = db.store.vault();
    let store = db.store.clone();
    let seen = before.clone();
    let blob = db
        .write(move |tx| {
            ring::rotate(tx, Purpose::Customer)?;
            let newer = tx.newer_vault(&tx.vault())?.expect("a new key");
            assert!(tx.newer_vault(&newer)?.is_none(), "there is nothing newer than that");
            assert!(Arc::ptr_eq(&store.vault(), &seen), "nobody else has it yet");
            Ok(newer.seal(Purpose::Customer, "p", b"x")?)
        })
        .await;
    assert!(!Arc::ptr_eq(&db.store.vault(), &before));
    assert_eq!(db.store.vault().open_value(Purpose::Customer, "p", &blob).unwrap().expose(), b"x");
}
