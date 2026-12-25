//! Opening, upgrading, master keys, copies, wiping.

use std::sync::Arc;
use std::time::Duration;

use blance_common::{TestClock, UserId};
use blance_store::{APP_VERSION, Options, Store, StoreError, inspect, new_instance, places, ring};
use blance_vault::{Domain, Master, Masters, Purpose, VaultError};
use rusqlite::Connection;

use crate::common::*;

fn with(masters: Masters) -> Options {
    Options { masters, clock: Arc::new(TestClock::default()), instance: new_instance() }
}

fn other_master() -> Masters {
    Masters::new(Master::new(1, [9; 32]), Vec::new())
}

#[tokio::test]
async fn an_empty_path_becomes_a_database_with_its_first_data_keys() {
    let db = Db::empty();
    let keys = db.read(ring::status).await;
    assert_eq!(keys.len(), 5);
    assert!(keys.iter().all(|key| key.active && key.master_version == 1));
    let info: (i64, String) = db
        .read(|c| Ok(c.query_row("SELECT version, min_app FROM schema_info", (), |r| Ok((r.get(0)?, r.get(1)?)))?))
        .await;
    assert_eq!(info, (1, "0.1.0".to_owned()));
    assert_eq!(APP_VERSION.split('.').count(), 3);
    let sealed = db.write(|tx| tx.seal(Purpose::Customer, "place", b"x")).await;
    db.store.close().await.unwrap();
    // The same keys are there after a restart.
    let again = db.second();
    let opened = again.read(move |c| c.open_sealed(Purpose::Customer, "place", &sealed)).await;
    assert_eq!(opened.expose(), b"x");
}

#[tokio::test]
async fn a_wrong_master_key_is_refused_and_nothing_is_changed() {
    let db = Db::shop().await;
    db.store.close().await.unwrap();
    let before = std::fs::read(&db.path).unwrap();
    let refused = [Store::open(&db.path, with(other_master())), Store::open_existing(&db.path, with(other_master()))];
    for result in refused {
        let error = result.unwrap_err();
        assert!(matches!(&error, StoreError::Vault(VaultError::WrongMaster { version: 1, .. })), "{error:?}");
        assert!(error.to_string().contains(&other_master().active().fingerprint()));
    }
    assert!(std::fs::read(&db.path).unwrap() == before, "not one byte");
    Store::open(&db.path, with(masters())).unwrap();
}

#[tokio::test]
async fn server_3_a_command_never_makes_or_upgrades_a_database() {
    let folder = folder();
    let path = folder.path().join("none.db");
    assert!(matches!(Store::open_existing(&path, with(masters())), Err(StoreError::Missing(_))));
    assert!(!path.exists());
    std::fs::write(&path, b"").unwrap();
    assert!(matches!(Store::open_existing(&path, with(masters())), Err(StoreError::Missing(_))));

    let db = Db::empty();
    db.store.close().await.unwrap();
    // A database from before the newest step.
    Connection::open(&db.path).unwrap().execute("DELETE FROM schema_info", ()).unwrap();
    let error = Store::open_existing(&db.path, with(masters())).unwrap_err();
    assert_eq!(
        error.to_string(),
        "This database must be upgraded first: run `blance-server migrate`. Nothing was changed."
    );
}

#[tokio::test]
async fn server_3_a_database_that_needs_a_newer_program_is_left_alone() {
    let db = Db::empty();
    db.store.close().await.unwrap();
    Connection::open(&db.path).unwrap().execute("INSERT INTO schema_info VALUES (2, '99.0.0', 0)", ()).unwrap();
    let before = std::fs::read(&db.path).unwrap();
    let error = Store::open(&db.path, with(masters())).unwrap_err();
    assert_eq!(error.to_string(), "This database needs version 99.0.0 or newer. Nothing was changed.");
    assert!(std::fs::read(&db.path).unwrap() == before);
    // A newer step that this program can live with.
    Connection::open(&db.path).unwrap().execute("UPDATE schema_info SET min_app = '0.1.0'", ()).unwrap();
    Store::open(&db.path, with(masters())).unwrap();
}

#[tokio::test]
async fn files_that_are_no_database_of_ours_are_refused() {
    let folder = folder();
    let path = folder.path().join("notes.txt");
    std::fs::write(
        &path,
        "dear diary, this is certainly not a database, but it is long enough to look like one ".repeat(9),
    )
    .unwrap();
    assert!(Store::open(&path, with(masters())).is_err());
    let path = folder.path().join("other.db");
    Connection::open(&path).unwrap().execute_batch("CREATE TABLE tokens (id)").unwrap();
    assert!(matches!(Store::open(&path, with(masters())), Err(StoreError::Unreadable(_))));
    assert!(Store::open(folder.path().join("no/such/folder/a.db"), with(masters())).is_err());
}

#[tokio::test]
async fn an_instance_has_a_plain_name() {
    let folder = folder();
    for name in ["", "with space", "a|b", &"x".repeat(65)] {
        let options = Options { instance: name.to_owned(), ..with(masters()) };
        assert!(matches!(Store::open(folder.path().join("a.db"), options), Err(StoreError::Refused(_))), "{name}");
    }
    let (a, b) = (new_instance(), new_instance());
    assert_eq!((a.len(), b.len()), (16, 16));
    assert_ne!(a, b);
}

#[tokio::test]
async fn two_servers_that_start_at_the_same_moment_make_one_set_of_keys() {
    // Several times: without patience one start in sixteen failed.
    for _ in 0..30 {
        let folder = folder();
        let path = folder.path().join("a.db");
        let threads: Vec<_> = (0..4)
            .map(|_| {
                let path = path.clone();
                std::thread::spawn(move || Store::open(path, with(masters())).unwrap())
            })
            .collect();
        let stores: Vec<Store> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        let mac = stores[0].vault().mac(Domain::ApiKey, b"k");
        assert!(stores.iter().all(|store| store.vault().mac(Domain::ApiKey, b"k") == mac));
    }
}

#[tokio::test]
async fn a_new_master_key_takes_over_with_one_command() {
    let db = Db::shop().await;
    let hash = db.store.vault().mac(Domain::ApiKey, b"k");
    db.store.close().await.unwrap();
    let both = Masters::new(Master::new(2, [2; 32]), vec![Master::new(1, [1; 32])]);
    let store = Store::open(&db.path, with(both)).unwrap();
    assert_eq!(store.write(ring::rewrap).await.unwrap(), 5);
    assert_eq!(store.write(ring::rewrap).await.unwrap(), 0);
    assert_eq!(store.vault().mac(Domain::ApiKey, b"k"), hash, "every key of a customer goes on working");
    store.close().await.unwrap();
    assert!(Store::open(&db.path, with(masters())).is_err(), "the old one alone does not open it any more");
    let store = Store::open(&db.path, with(Masters::new(Master::new(2, [2; 32]), Vec::new()))).unwrap();
    assert!(store.read(ring::status).await.unwrap().iter().all(|key| key.master_version == 2));
}

#[tokio::test]
async fn security_7_after_a_rotation_the_other_server_opens_and_finds_everything_at_once() {
    let old = Db::shop().await;
    let new = old.second();
    // Both have the first keys. Now one server rotates, and uses the new keys in the same moment.
    new.write(|tx| {
        ring::rotate(tx, Purpose::Customer)?;
        ring::rotate(tx, Purpose::Lookup)
    })
    .await;
    let (sealed, hash) = new
        .write(|tx| {
            let sealed = tx.seal(Purpose::Customer, &places::user_email(UserId(2)), b"new@example.com")?;
            Ok((sealed, tx.vault().mac(Domain::ApiKey, b"a new key")))
        })
        .await;
    let place = places::user_email(UserId(2));
    let opened = old.read(move |c| c.open_sealed_text(Purpose::Customer, &place, &sealed)).await;
    assert_eq!(opened.expose(), "new@example.com");
    // A lookup that finds nothing asks once whether there are newer keys.
    let fresh = old.second();
    let vault = fresh.store.vault();
    assert!(vault.macs(Domain::ApiKey, b"a new key").any(|mac| mac == hash));
    assert_eq!(vault.macs(Domain::ApiKey, b"a new key").count(), 2);
    let none = fresh.read(move |c| c.newer_vault(&vault)).await;
    assert!(none.is_none());
    let error = new.store.write(|tx| ring::rotate(tx, Purpose::Identity)).await.unwrap_err();
    assert!(matches!(error, StoreError::Vault(_)));
}

#[tokio::test]
async fn an_unknown_data_key_is_looked_for_once_a_second_at_most() {
    let db = Db::shop().await;
    let mut blob = db.write(|tx| tx.seal(Purpose::Customer, "p", b"x")).await;
    // The number of a data key that nobody has made.
    blob[8] = 77;
    for _ in 0..3 {
        let blob = blob.clone();
        let error = db.store.read(move |c| c.open_sealed(Purpose::Customer, "p", &blob)).await.unwrap_err();
        assert!(matches!(error, StoreError::Vault(VaultError::UnknownKey(77))), "{error:?}");
    }
    let broken = db.store.read(|c| c.open_sealed_text(Purpose::Customer, "p", b"nonsense")).await;
    assert!(matches!(broken, Err(StoreError::Vault(VaultError::Format))));
    let not_text = db.write(|tx| tx.seal(Purpose::Customer, "p", &[0xff, 0xfe])).await;
    assert!(db.store.read(move |c| c.open_sealed_text(Purpose::Customer, "p", &not_text)).await.is_err());
}

#[tokio::test]
async fn a_copy_is_whole_while_others_write() {
    let db = Db::shop().await;
    let until = std::time::Instant::now() + Duration::from_millis(400);
    let writers: Vec<_> = (0..8)
        .map(|_| {
            let store = db.store.clone();
            tokio::spawn(async move {
                while std::time::Instant::now() < until {
                    let done = store
                        .write(|tx| {
                            let blance_store::ledger::Admission::Reserved(held) =
                                blance_store::ledger::reserve(tx, &want(output(1)))?
                            else {
                                return Ok(());
                            };
                            blance_store::ledger::settle(tx, &used(held.request, 1))?;
                            Ok::<_, StoreError>(())
                        })
                        .await;
                    done.unwrap();
                }
            })
        })
        .collect();
    let copy = db.folder.path().join("copy.db");
    tokio::time::sleep(Duration::from_millis(50)).await;
    db.store.backup_into(&copy).await.unwrap();
    for writer in writers {
        writer.await.unwrap();
    }
    let seen = inspect(&copy, db.store.now()).unwrap();
    assert!(seen.is_good(), "{seen:?}");
    assert_eq!((seen.versions.len(), seen.customers), (1, 2));
    assert!(seen.requests > 0 && seen.newest == Some(db.store.now()));
    // It never overwrites anything.
    assert!(matches!(db.store.backup_into(&copy).await, Err(StoreError::Io(_))));
    assert!(db.store.backup_into(db.folder.path().join("no/folder/x.db")).await.is_err());
    // A restored copy opens like the original.
    let restored = Store::open(&copy, with(masters())).unwrap();
    assert_eq!(restored.read(|c| Ok::<_, StoreError>(blance_store::ledger::check(c)?.len())).await.unwrap(), 0);
}

#[tokio::test]
async fn an_inspection_finds_damage_and_wrong_sums() {
    let db = Db::shop().await;
    db.sql("UPDATE wallets SET balance = balance + 1 WHERE user_id = 1").await;
    let copy = db.folder.path().join("copy.db");
    db.store.backup_into(&copy).await.unwrap();
    let seen = inspect(&copy, db.store.now()).unwrap();
    assert!(!seen.is_good() && seen.damage.is_empty());
    assert_eq!(seen.violations[0].rule, "INV-3");
    let c = Connection::open(&copy).unwrap();
    c.execute_batch("PRAGMA foreign_keys = OFF; DELETE FROM users WHERE id = 2").unwrap();
    drop(c);
    let seen = inspect(&copy, db.store.now()).unwrap();
    assert!(seen.damage.iter().any(|line| line.contains("names a missing users")), "{seen:?}");
    assert!(matches!(inspect(db.folder.path().join("none.db"), db.store.now()), Err(StoreError::Missing(_))));
}

#[tokio::test]
async fn security_9_what_was_deleted_is_gone_from_the_file_after_a_checkpoint() {
    let db = Db::shop().await;
    let secret = "budi.santoso.0812-3456-7890";
    db.write(move |tx| {
        tx.execute("INSERT INTO notes (user_id, at, text) VALUES (1, 0, ?1)", [secret])?;
        tx.execute("UPDATE users SET display_name = ?1 WHERE id = 1", [secret])?;
        Ok(())
    })
    .await;
    let is_there = || {
        ["blance.db", "blance.db-wal"]
            .iter()
            .filter_map(|name| std::fs::read(db.folder.path().join(name)).ok())
            .any(|bytes| bytes.windows(secret.len()).any(|w| w == secret.as_bytes()))
    };
    assert!(is_there());
    db.write(|tx| {
        tx.execute("UPDATE notes SET text = ''", ())?;
        tx.execute("UPDATE users SET display_name = '' WHERE id = 1", ())?;
        Ok(())
    })
    .await;
    assert!(db.store.checkpoint().await.unwrap());
    assert!(!is_there());
    assert_eq!(std::fs::metadata(db.folder.path().join("blance.db-wal")).unwrap().len(), 0);
}

#[tokio::test]
async fn the_store_can_be_shown_in_a_log() {
    let db = Db::empty();
    let shown = format!("{:?}", db.store);
    assert!(shown.contains("blance.db") && shown.contains(db.store.instance()) && !shown.contains("Master"));
}

#[tokio::test]
async fn rule_80_3_a_look_at_a_database_says_whether_the_key_fits_and_changes_nothing() {
    let db = Db::shop().await;
    db.store.close().await.unwrap();
    let before = std::fs::read(&db.path).unwrap();
    assert_eq!(Store::preview(&db.path, &masters()).unwrap(), Vec::<i64>::new());
    let other = Masters::new(Master::new(1, [9; 32]), Vec::new());
    assert!(matches!(Store::preview(&db.path, &other), Err(StoreError::Vault(_))));
    assert!(matches!(Store::preview(db.folder.path().join("none.db"), &masters()), Err(StoreError::Missing(_))));
    assert!(before == std::fs::read(&db.path).unwrap(), "the file is as it was");
}
