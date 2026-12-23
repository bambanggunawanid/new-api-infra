//! New data keys while everything goes on, and the paper copy of the master key (35-security.md 7, accounts.md 3.2, 9.3).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use blance_accounts::Role;
use blance_accounts::house::OpsError;
use blance_accounts::house::keys::find_key;
use blance_accounts::house::operators::By;
use blance_accounts::house::programs::NewToken;
use blance_common::Ms;
use blance_shapes::Scope;
use blance_vault::{Master, Masters, Purpose};

use super::common::{Shop, hours, minutes, peer, says, sent_back};

fn host() -> By {
    By::host("root")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn security_7_every_key_is_renewed_while_requests_go_on() {
    let shop = Shop::new();
    let boss = shop.boss("ayu", Role::Owner).await;
    let provider = shop.db.provider("maker", "https://maker.example.com", "secret-key-1").await;
    let (budi, visit) = shop.buyer("budi").await;
    let mut keys = Vec::new();
    for _ in 0..450 {
        keys.push(shop.db.key(&budi).await);
    }
    let token =
        shop.accounts.create_token(&visit, NewToken { name: "x".to_owned(), ..NewToken::default() }, None).await;
    let token = token.unwrap().secret;

    // Another server on the same file, whose own copy of the keys is up to a second old.
    let second = Shop::on(shop.db.second());
    let (stop, asked) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU32::new(0)));
    let asking = [shop.db.store.clone(), second.db.store.clone()].map(|store| {
        let (keys, stop, asked) = (keys.clone(), stop.clone(), asked.clone());
        tokio::spawn(async move {
            let mut at = 0;
            while !stop.load(Ordering::Relaxed) {
                let secret = keys[at % keys.len()].secret.clone();
                let found = store.read(move |c| find_key(c, &secret)).await.unwrap();
                assert_eq!(found, Some(keys[at % keys.len()].row), "request {at}");
                asked.fetch_add(1, Ordering::Relaxed);
                at += 7;
            }
        })
    });
    for purpose in [Purpose::Lookup, Purpose::Customer, Purpose::Provider, Purpose::Audit] {
        shop.accounts.rotate_data_key(host(), purpose).await.unwrap();
        shop.accounts.reseal().await.unwrap();
    }
    stop.store(true, Ordering::Relaxed);
    for task in asking {
        task.await.unwrap();
    }
    assert!(asked.load(Ordering::Relaxed) > 20, "requests went on: {asked:?}");
    let done = shop.accounts.reseal().await.unwrap();
    assert_eq!((done.values, done.hashes, done.closed), (0, 0, 0), "nothing is left to do");
    assert_eq!(shop.accounts.vault_status().await.unwrap().waiting, 0);

    // Everything still opens and is still found.
    let shown = shop.accounts.reveal_key(&visit, keys[0].id).await.unwrap();
    assert_eq!(shown.expose(), keys[0].secret.expose());
    assert!(shop.accounts.token(token.expose(), Scope::AccountRead, &visit.network).await.is_ok());
    assert!(shop.accounts.ops_visit(&sent_back(&boss.cookie), &peer("ayu")).await.unwrap().is_some());
    assert!(
        shop.accounts.rotate_data_key(shop.with_code(&boss), Purpose::Lookup).await.is_ok(),
        "the second factor too"
    );
    let catalogue = shop.db.store.catalogue();
    assert!(catalogue.provider(provider.id).unwrap().keys[0].secret.is_some());
    assert!(shop.log().await.contains(&"vault.rotated".to_owned()));
}

#[tokio::test]
async fn the_job_seals_again_and_throws_the_old_key_away_a_day_later() {
    let shop = Shop::new();
    let (budi, _) = shop.buyer("budi").await;
    let key = shop.db.key(&budi).await;
    // A key of a provider that has moved behind our back: it does not open and must not hold the others up.
    shop.db.provider("gone", "https://maker.example.com", "secret-key-1").await;
    shop.db.provider("here", "https://maker.example.com", "secret-key-2").await;
    shop.db.sql("UPDATE providers SET base_url = 'https://moved.example.com' WHERE name = 'gone'").await;
    let job = shop.accounts.house_jobs().into_iter().find(|job| job.name == "reseal").unwrap();
    let run = || (job.run)(shop.db.store.now());
    let old = || shop.db.one::<i64>("SELECT count(*) FROM data_keys WHERE state = 'old'");
    run().await.unwrap();
    shop.accounts.rotate_data_key(host(), Purpose::Customer).await.unwrap();
    shop.accounts.rotate_data_key(host(), Purpose::Provider).await.unwrap();
    assert!(shop.accounts.vault_status().await.unwrap().waiting >= 4);
    for _ in 0..3 {
        run().await.unwrap();
        shop.db.later(minutes(1));
    }
    assert_eq!(shop.accounts.vault_status().await.unwrap().waiting, 1, "only the one that does not open");
    assert_eq!(old().await, 2);
    shop.db.later(hours(25));
    run().await.unwrap();
    assert_eq!(old().await, 1, "the key for customers went, the other one is still needed");
    let shown = shop.accounts.reveal_key(&shop.visit(&budi), key.id).await.unwrap();
    assert_eq!(shown.expose(), key.secret.expose());
    let refused = shop.accounts.rotate_data_key(host(), Purpose::Identity).await;
    assert!(says(refused).starts_with("The key for identities is never changed"));
}

#[tokio::test]
async fn one_key_that_does_not_open_does_not_hold_the_others_up() {
    let shop = Shop::new();
    let budi = shop.db.customer("budi").await;
    let (bad, good) = (shop.db.key(&budi).await, shop.db.key_with(&budi, |k| k.tile = 1).await);
    shop.db.sql(format!("UPDATE api_keys SET secret_enc = zeroblob(80) WHERE id = {}", bad.row.0)).await;
    let hash = || shop.db.one::<Vec<u8>>(format!("SELECT lookup_hash FROM api_keys WHERE id = {}", good.row.0));
    let before = hash().await;
    shop.accounts.rotate_data_key(host(), Purpose::Lookup).await.unwrap();
    let job = shop.accounts.house_jobs().into_iter().find(|job| job.name == "reseal").unwrap();
    for _ in 0..30 {
        (job.run)(shop.db.store.now()).await.unwrap();
        shop.db.later(hours(1));
    }
    assert_ne!(before, hash().await);
    // Once under the old hash, once because it is not sealed as anything we know.
    assert_eq!(shop.accounts.vault_status().await.unwrap().closed, 2, "an operator can see that something is wrong");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_key_is_not_forgotten_by_the_last_pass_of_the_one_before() {
    for round in 0..20 {
        let shop = Shop::new();
        let budi = shop.db.customer("budi").await;
        shop.db.key(&budi).await;
        let job = shop.accounts.house_jobs().into_iter().find(|job| job.name == "reseal").unwrap();
        let run = async || (job.run)(shop.db.store.now()).await.unwrap();
        shop.accounts.rotate_data_key(host(), Purpose::Customer).await.unwrap();
        run().await;
        run().await;
        shop.db.later(hours(25));
        // The second change falls somewhere into the pass that would finish the first one.
        let accounts = shop.accounts.clone();
        let change = async move {
            for _ in 0..round {
                accounts.vault_status().await.unwrap();
            }
            accounts.rotate_data_key(host(), Purpose::Customer).await.unwrap();
        };
        tokio::join!(run(), change);
        for _ in 0..3 {
            shop.db.later(hours(2));
            run().await;
        }
        assert_eq!(shop.accounts.vault_status().await.unwrap().waiting, 0, "round {round}");
    }
}

#[tokio::test]
async fn accounts_9_3_the_paper_copy_is_confirmed_by_its_fingerprint() {
    let shop = Shop::new();
    let boss = shop.boss("ayu", Role::Owner).await;
    let status = shop.accounts.vault_status().await.unwrap();
    assert_eq!((status.master_version, status.copy_confirmed_at, status.keys.len()), (1, None, 5));
    assert!(says(shop.accounts.confirm_master_copy(host(), "00000000".to_owned()).await).starts_with("This is not"));
    shop.accounts.confirm_master_copy(host(), format!(" {} ", status.fingerprint.to_uppercase())).await.unwrap();
    assert_eq!(shop.accounts.vault_status().await.unwrap().copy_confirmed_at, Some(shop.db.store.now()));
    // From the console an owner needs a code for everything that changes keys.
    let without = shop.accounts.rewrap_data_keys(By::operator(&boss.visit)).await;
    assert!(matches!(without, Err(OpsError::CodeNeeded)));

    // The next master key: the paper copy of the old one counts for nothing any more.
    shop.db.store.close().await.unwrap();
    let both = Masters::new(Master::new(2, [2; 32]), vec![Master::new(1, [1; 32])]);
    let next = Shop::on(shop.db.second_with(both).unwrap());
    let status = next.accounts.vault_status().await.unwrap();
    assert_eq!((status.master_version, status.copy_confirmed_at), (2, None::<Ms>));
    assert_eq!(next.accounts.rewrap_data_keys(host()).await.unwrap(), 5);
    assert_eq!(next.accounts.rewrap_data_keys(host()).await.unwrap(), 0);
    next.db.store.close().await.unwrap();
    let only = |version, byte| Masters::new(Master::new(version, [byte; 32]), Vec::new());
    assert!(shop.db.second_with(only(2, 2)).is_ok(), "the old master key is not needed any more");
    assert!(shop.db.second_with(only(1, 1)).is_err());
}
