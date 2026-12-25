//! Dead servers, without waiting for 45 seconds: what was seen of their leases is dated back.

use super::*;
use crate::common::*;
use crate::names::StateBy;

/// Another server that has requests running and then stops moving. Returns its name.
async fn dead_server(db: &Db, requests: u32) -> String {
    let dead = db.second();
    dead.store.go_live("blue").await.unwrap();
    for _ in 0..requests {
        dead.hold(output(10)).await;
    }
    let name = dead.store.instance().to_owned();
    let leases = dead.read(leases::all).await;
    // Dropping the store would give the lease back, as a server that stops in peace does.
    std::mem::forget(dead);
    let seen = Instant::now().checked_sub(leases::DEAD_AFTER).unwrap();
    // On a slow machine the watcher has seen the row already, and the first time counts.
    let mut liveness = lock(&db.store.shared().liveness);
    *liveness = leases::Liveness::default();
    liveness.look(leases, seen);
    name
}

#[tokio::test]
async fn money_3_3_the_holds_of_a_dead_server_are_released_and_its_lease_goes() {
    let db = Db::shop().await;
    let own = db.hold(output(7)).await;
    dead_server(&db, 1_100).await;
    assert_eq!(db.store.release_lost().await.unwrap(), 1_100, "more than one portion");
    assert!(db.read(leases::all).await.is_empty());
    assert_eq!(db.wallet().await.held, own.hold, "never its own");
    assert_eq!(db.store.release_lost().await.unwrap(), 0);
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_3_a_server_that_moves_again_in_the_last_moment_keeps_its_holds() {
    let db = Db::shop().await;
    dead_server(&db, 1).await;
    db.sql("UPDATE leases SET until = until + 5000").await;
    assert_eq!(db.store.release_lost().await.unwrap(), 0);
    assert_eq!(db.wallet().await.held, RP(10));
}

#[tokio::test]
async fn server_2_the_jobs_of_a_dead_server_are_taken_over() {
    let db = Db::shop().await;
    let name = dead_server(&db, 0).await;
    let holder = name.clone();
    db.write(move |tx| leases::make_active(tx, &holder)).await;
    // It moves again: the jobs stay with it.
    db.sql("UPDATE leases SET until = until + 5000 WHERE name LIKE 'instance:%'").await;
    let seen = lock(&db.store.shared().liveness).dead(Instant::now());
    assert!(!db.write(move |tx| leases::take_active(tx, &seen)).await);
    db.sql("UPDATE leases SET until = until - 5000 WHERE name LIKE 'instance:%'").await;
    let seen = lock(&db.store.shared().liveness).dead(Instant::now());
    assert!(db.write(move |tx| leases::take_active(tx, &seen)).await);
    assert_eq!(db.read(leases::active).await.as_deref(), Some(db.store.instance()));
}

#[tokio::test]
async fn closures_see_the_snapshots_and_the_key_ring() {
    let db = Db::shop().await;
    let (models, minimum) = db.write(|tx| Ok((tx.catalogue().models.len(), tx.settings().pay.min_idr))).await;
    assert_eq!((models, minimum), (4, 20_000));
    assert!(Arc::ptr_eq(&db.read(|c| Ok(c.catalogue())).await, &db.store.catalogue()));
    assert_eq!(db.store.clock().now(), db.store.now());
}

#[tokio::test]
async fn a_table_that_cannot_be_read_leaves_the_last_snapshot() {
    let db = Db::shop().await;
    db.sql("ALTER TABLE routes RENAME TO hidden").await;
    db.sql("UPDATE models SET name = 'New' WHERE id = 1").await;
    assert_eq!(db.store.catalogue().model("plain").unwrap().name, "plain");
    let key = db.write(|tx| key(tx, UserId(1), RP(5), blance_shapes::CapPeriod::Total)).await;
    assert!(db.write(move |tx| ledger::close_key(tx, key, StateBy::Customer, None)).await, "everything else goes on");
    db.sql("ALTER TABLE hidden RENAME TO routes").await;
    db.sql("UPDATE models SET name = 'Newer' WHERE id = 1").await;
    assert_eq!(db.store.catalogue().model("plain").unwrap().name, "Newer");
}

/// While somebody reads, the log grows. A statement that never ends would fill the disk.
#[tokio::test]
async fn a_read_that_takes_too_long_is_ended() {
    let db = Db::shop().await;
    let readers = Arc::new(Readers::with_limit(db.store.shared().clone(), Duration::from_millis(100)));
    let begun = Instant::now();
    let endless = readers.clone().read(
        |c| {
            let sql = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT count(*) FROM n";
            Ok::<i64, StoreError>(c.query_row(sql, (), |r| r.get(0))?)
        },
        Location::caller(),
    );
    assert!(matches!(endless.await, Err(StoreError::Sqlite(_))));
    assert!(begun.elapsed() < Duration::from_secs(5));
    // The connection is as good as before.
    let models = readers.read(
        |c| Ok::<i64, StoreError>(c.query_row("SELECT count(*) FROM models", (), |r| r.get(0))?),
        Location::caller(),
    );
    assert_eq!(models.await.unwrap(), 4);
}
