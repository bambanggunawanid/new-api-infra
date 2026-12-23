//! Accounts and keys from the old gateway (accounts.md 12, 30-accounts.md 15, E45).

use std::path::PathBuf;

use blance_accounts::AccountState;
use blance_accounts::house::import::{ImportError, ImportWish, Report};
use blance_accounts::house::keys::find_key;
use blance_accounts::house::operators::By;
use blance_common::Secret;
use blance_money::Micros;
use blance_shapes::{Key, KeyState};
use blance_store::facts;
use blance_store::names::ProviderState;
use rusqlite::Connection;

use super::common::Shop;

/// The columns of the old tables that matter, in their own order and with their own names.
const TABLES: &str = "
CREATE TABLE users (id integer PRIMARY KEY AUTOINCREMENT, username text, password text NOT NULL, display_name text,
  role integer DEFAULT 1, status integer DEFAULT 1, email text, quota integer DEFAULT 0, `group` varchar(64) DEFAULT 'default',
  deleted_at datetime, remark varchar(255), created_at integer, last_login_at integer DEFAULT 0);
CREATE TABLE tokens (id integer PRIMARY KEY AUTOINCREMENT, user_id integer, `key` varchar(128), status integer DEFAULT 1,
  name text, expired_time integer DEFAULT -1, remain_quota integer DEFAULT 0, unlimited_quota numeric,
  model_limits_enabled numeric, model_limits text, allow_ips text DEFAULT '', used_quota integer DEFAULT 0,
  `group` text DEFAULT '', deleted_at datetime);
CREATE TABLE channels (id integer PRIMARY KEY AUTOINCREMENT, type integer DEFAULT 0, `key` text NOT NULL, name text,
  base_url text DEFAULT '');
CREATE TABLE orders (id text, status text);";

const HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHRzYWx0$AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

/// 48 letters, as the old gateway kept a key: without `sk-`.
fn letters(first: char) -> String {
    first.to_string().repeat(48)
}

fn old_gateway(shop: &Shop, more: &str) -> PathBuf {
    let path = shop.db.folder().join("one-api.db");
    let _ = std::fs::remove_file(&path);
    let db = Connection::open(&path).unwrap();
    db.execute_batch(TABLES).unwrap();
    db.execute_batch(&format!(
        "INSERT INTO users (id, username, password, role, quota, status, email, deleted_at, created_at) VALUES
           (1, 'root', '{HASH}', 100, 5, 1, '', NULL, 1), (2, 'Budi', '{HASH}', 1, 2500000, 1, '', NULL, 1700000000),
           (3, 'dewi', '{HASH}', 1, -35, 2, 'Dewi@Example.com', NULL, NULL), (4, 'gone', 'x', 1, 9, 1, '', '2026-12-20', 1),
           (5, 'eko', 'unknown', 1, 0, 1, '', NULL, 1);
         INSERT INTO tokens (user_id, `key`, status, name, remain_quota, used_quota, unlimited_quota, expired_time,
                             model_limits_enabled, model_limits, allow_ips, `group`, deleted_at) VALUES
           (2, '{a}', 1, 'plain', 1000000, 500000, 0, -1, 0, '', '', '', NULL),
           (2, '{b}', 2, 'paused', 10, 0, 0, -1, 0, '', '', 'default', NULL),
           (2, '{c}', 4, 'below zero', -38, 651, 0, -1, 0, '', '', '', NULL),
           (2, '{d}', 1, 'limited', 100, 0, 0, 1830297599, 1, 'gpt-x,claude-y', '10.0.0.1' || char(10) || '203.0.113.0/24', 'vip', NULL),
           (2, '{e}', 1, 'no limit', 0, 7, 1, -1, 0, '', '', '', NULL),
           (2, '{f}', 1, 'nothing', 0, 0, 0, -1, 0, '', '', '', NULL),
           (2, '{g}', 1, 'odd address', 5, 0, 0, -1, 0, '', '10.0.0.1' || char(10) || 'office', '', NULL),
           (3, '{h}', 1, '', 5, 0, 0, -1, 0, '', '', '', NULL),
           (3, 'short', 1, 'strange', 5, 0, 0, -1, 0, '', '', '', NULL),
           (2, '{i}', 1, 'deleted', 5, 0, 0, -1, 0, '', '', '', '2026-12-20'),
           (1, '{j}', 1, 'of root', 5, 0, 0, -1, 0, '', '', '', NULL);
         INSERT INTO channels (type, `key`, name, base_url) VALUES
           (14, 'maker-key-0001' || char(10) || 'maker-key-0002', 'maker', ''), (1, 'inner-key-0001', 'inside', 'http://172.30.0.40:8000');
         INSERT INTO orders VALUES ('TU-1', 'credited'), ('TU-2', 'needs_review');",
        a = letters('a'), b = letters('b'), c = letters('c'), d = letters('d'), e = letters('e'), f = letters('f'),
        g = letters('g'), h = letters('h'), i = letters('i'), j = letters('j'),
    ))
    .unwrap();
    db.execute_batch(more).unwrap();
    path
}

async fn import(shop: &Shop, from: PathBuf, commit: bool) -> Result<Report, ImportError> {
    shop.accounts.import_old(ImportWish { billing: Some(from.clone()), from, rate: 16_000, commit }).await
}

async fn key(shop: &Shop, letter: char) -> Key {
    let secret = Secret::new(format!("sk-{}", letters(letter)));
    shop.db.read(move |c| facts::key(c, find_key(c, &secret)?.unwrap())).await
}

#[tokio::test]
async fn e45_a_try_says_exactly_what_the_import_then_does() {
    let shop = Shop::new();
    let path = old_gateway(&shop, "");
    let tried = import(&shop, path.clone(), false).await.unwrap();
    assert!(!tried.committed);
    assert_eq!(shop.db.one::<i64>("SELECT (SELECT count(*) FROM users) + (SELECT count(*) FROM api_keys)").await, 0);
    let done = import(&shop, path.clone(), true).await.unwrap();
    assert_eq!(Report { committed: true, ..tried }, done);
    assert_eq!((done.accounts.new, done.keys.new, done.providers), (3, 8, 1));
    assert_eq!(done.balance.new, Micros::rupiah(80_000).get(), "2.500.000 units are 5 dollars");
    assert!(done.accounts.fits() && done.keys.fits() && done.balance.fits());
    assert!(matches!(import(&shop, path, true).await, Err(ImportError::Again)));
    shop.db.is_sound().await;
    assert_eq!(shop.log().await, ["import.done"]);

    // The customers' own keys work on, with what they had left.
    let plain = key(&shop, 'a').await;
    assert_eq!((plain.cap_idr_micro, plain.spent_idr_micro), (Micros::rupiah(48_000), Micros::rupiah(16_000)));
    assert_eq!((plain.state, plain.prefix.as_str()), (KeyState::Unused, "sk-aaaa"));
    assert_eq!(key(&shop, 'b').await.state, KeyState::Paused);
    assert_eq!(key(&shop, 'c').await.state, KeyState::AtCap);
    let limited = key(&shop, 'd').await;
    assert_eq!(limited.models, Some(vec!["claude-y".to_owned(), "gpt-x".to_owned()]), "also names we do not know");
    assert_eq!(limited.addresses, Some(vec!["10.0.0.1/32".to_owned(), "203.0.113.0/24".to_owned()]));
    assert!(limited.expires_at.is_some());
    for letter in ['e', 'f', 'g'] {
        let key = key(&shop, letter).await;
        assert_eq!((key.state, key.cap_idr_micro), (KeyState::Paused, Micros::rupiah(1)), "{letter}");
    }
    assert_eq!(key(&shop, 'h').await.name, "Key 8");
    for (letter, tile) in [('a', 0), ('b', 1), ('c', 2), ('d', 3)] {
        assert_eq!(key(&shop, letter).await.tile, tile);
    }

    let (state, email): (String, bool) = shop
        .db
        .read(|c| {
            let sql =
                "SELECT state, email_enc IS NOT NULL AND email_verified_at IS NULL FROM users WHERE username = 'dewi'";
            Ok(c.query_row(sql, (), |r| Ok((r.get(0)?, r.get(1)?)))?)
        })
        .await;
    assert_eq!((state.as_str(), email), (AccountState::Frozen.as_str(), true));
    let catalogue = shop.db.store.catalogue();
    let maker = &catalogue.providers[0];
    assert_eq!((maker.state, maker.base_url.as_str()), (ProviderState::Off, "https://api.anthropic.com"));
    assert_eq!(maker.keys.iter().filter(|k| k.secret.is_some()).count(), 2);

    let remarks = done.remarks.join("\n");
    for says in [
        "Not imported: 1 administrator.",
        "Budi is written budi",
        "eko has no password that works here.",
        "dewi was disabled",
        "dewi was 35 units below zero.",
        "The key no limit of budi had no limit.",
        "The key nothing of budi had nothing left",
        "The key below zero of budi has spent more",
        "was in the group vip",
        "The key odd address of budi has an address that cannot be read.",
        "The key strange of dewi does not have the usual form",
        "The provider maker is here, switched off.",
        "The provider inside was left out: The address must begin with https://.",
        "TU-2 (needs_review)",
    ] {
        assert!(remarks.contains(says), "{says}\n{remarks}");
    }
    // Nothing secret in the report: it is kept.
    let kept: String = shop.db.one("SELECT report FROM import_runs").await;
    assert!(!kept.contains("aaaa") && !kept.contains("maker-key"));
    // Somebody without a password gets a first one by the usual link.
    let eko: String = shop.db.one("SELECT public_id FROM users WHERE username = 'eko'").await;
    let link = shop.accounts.new_password_link(By::host("root"), eko.parse().unwrap(), "after the move".to_owned());
    assert!(link.await.is_ok());
}

#[tokio::test]
async fn an_import_that_is_not_clear_changes_nothing() {
    let shop = Shop::new();
    let same = format!("INSERT INTO users (username, password) VALUES ('BUDI', '{HASH}')");
    let path = old_gateway(&shop, &same);
    let error = import(&shop, path, true).await.unwrap_err();
    assert_eq!(
        error.to_string(),
        "These user names would be the same: Budi (number 2) and BUDI (number 6). Rename them in the old gateway first."
    );

    shop.buyer("budi").await;
    let path = old_gateway(&shop, "");
    assert!(
        import(&shop, path.clone(), true).await.unwrap_err().to_string().contains("an account that is here already")
    );
    assert_eq!(shop.db.one::<i64>("SELECT count(*) FROM users").await, 1);

    let rate = shop.accounts.import_old(ImportWish { from: path.clone(), billing: None, rate: 16, commit: true }).await;
    assert!(matches!(rate, Err(ImportError::Rate)));
    assert!(matches!(import(&shop, shop.db.folder().join("none.db"), true).await, Err(ImportError::Missing(_))));
    let other = shop.db.folder().join("notes.txt");
    std::fs::write(&other, "not a database, but a text that is long enough to be read as one").unwrap();
    assert!(matches!(import(&shop, other, true).await, Err(ImportError::Unreadable(_))));
    std::fs::write(shop.db.folder().join("one-api.db-wal"), "changes that are not in the file").unwrap();
    assert!(matches!(import(&shop, path, true).await, Err(ImportError::Unwritten(_))));
}

/// Nothing but the tables and these rows.
fn small_gateway(shop: &Shop, rows: &str) -> PathBuf {
    let path = shop.db.folder().join("small.db");
    let _ = std::fs::remove_file(&path);
    let db = Connection::open(&path).unwrap();
    db.execute_batch(TABLES).unwrap();
    db.execute_batch(&rows.replace("HASH", HASH)).unwrap();
    path
}

async fn rows(shop: &Shop) -> i64 {
    let count = ["users", "api_keys", "ledger", "import_runs"].map(|table| format!("(SELECT count(*) FROM {table})"));
    shop.db.one(format!("SELECT {}", count.join(" + "))).await
}

/// The old gateway: -1 is "never", and every other number that is smaller than now is over.
#[tokio::test]
async fn a_key_that_had_ended_there_has_ended_here() {
    let shop = Shop::new();
    let path = small_gateway(
        &shop,
        &format!(
            "INSERT INTO users (id, username, password) VALUES (1, 'budi', 'HASH');
             INSERT INTO tokens (user_id, `key`, name, expired_time, remain_quota) VALUES
               (1, '{}', 'zero', 0, 100), (1, '{}', 'minus two', -2, 100), (1, '{}', 'past', 1700000000, 100),
               (1, '{}', 'never', -1, 100);",
            letters('a'),
            letters('b'),
            letters('c'),
            letters('d')
        ),
    );
    let report = import(&shop, path, true).await.unwrap();
    for (letter, state) in
        [('a', KeyState::Expired), ('b', KeyState::Expired), ('c', KeyState::Expired), ('d', KeyState::Unused)]
    {
        assert_eq!(key(&shop, letter).await.state, state, "{letter}");
    }
    assert_eq!(report.remarks.len(), 2, "the two without a date: {:?}", report.remarks);
}

#[tokio::test]
async fn nobody_is_left_out_without_a_word() {
    let shop = Shop::new();
    let path = small_gateway(
        &shop,
        &format!(
            "INSERT INTO users (id, username, password, quota, role) VALUES (1, 'budi', 'HASH', 500000, 1),
               (2, 'sari', 'HASH', 9000000, NULL), (3, 'tono', 'HASH', 0, 0), (4, 'root', 'HASH', 0, 100),
               (5, 'boss', 'HASH', 500000, 10);
             INSERT INTO tokens (user_id, `key`, name, remain_quota) VALUES (2, '{}', 'of sari', 100);",
            letters('a')
        ),
    );
    let report = import(&shop, path, true).await.unwrap();
    let not = "Not imported, because this is not the account of a customer:";
    assert_eq!(
        report.remarks,
        [
            "Not imported: 2 administrators. Invite operators anew.".to_owned(),
            format!("{not} sari (number 2), with Rp 288.000 and 1 key."),
            format!("{not} tono (number 3), with Rp 0 and 0 keys."),
            format!("{not} boss (number 5), with Rp 16.000 and 0 keys."),
        ]
    );
}

#[tokio::test]
async fn two_equal_keys_are_named_with_their_owners() {
    let shop = Shop::new();
    let path = small_gateway(
        &shop,
        &format!(
            "INSERT INTO users (id, username, password) VALUES (1, 'budi', 'HASH'), (2, 'dewi', 'HASH');
             INSERT INTO tokens (user_id, `key`, name) VALUES (1, '{0}', 'one'), (2, 'sk-{0}', 'two');",
            letters('a')
        ),
    );
    assert_eq!(
        import(&shop, path, true).await.unwrap_err().to_string(),
        "These keys are the same: one of budi (number 1) and two of dewi (number 2). Delete one of them in the old gateway first."
    );
    assert_eq!(rows(&shop).await, 0);
}

#[tokio::test]
async fn strange_numbers_change_nothing_or_stay_readable() {
    let user = |columns: &str, values: &str| {
        format!("INSERT INTO users (username, password, {columns}) VALUES ('budi', 'HASH', {values})")
    };
    let long = "\u{130}".repeat(900);
    let mut cases = vec![
        user("quota", "9223372036854775807"),
        user("quota", "-9223372036854775808"),
        user("quota", "1.5e300"),
        user("quota", "'much'"),
        user("quota, created_at, last_login_at", "5, 9223372036854775807, 9223372036854775807"),
        user("display_name, remark", &format!("'{long}', '{long}'")),
        format!("INSERT INTO users (username, password) VALUES ('{long}', 'HASH'), (char(0) || 'budi', 'HASH')"),
    ];
    for (columns, values) in [
        ("remain_quota, used_quota", "9223372036854775807, 9223372036854775807"),
        ("remain_quota, used_quota", "-9223372036854775808, -9223372036854775808"),
        ("remain_quota, used_quota", "500, -400"),
        ("remain_quota, expired_time", "500, 9223372036854775807"),
        ("remain_quota, expired_time", "500, -9223372036854775808"),
        ("remain_quota, expired_time", "500, 1830297599000"),
        ("remain_quota, model_limits_enabled, model_limits", "500, 1, ',,'"),
        ("remain_quota, model_limits_enabled, model_limits", "500, 1, NULL"),
        ("remain_quota, allow_ips", "500, '0.0.0.0/0'"),
        ("remain_quota, unlimited_quota", "500, 'yes'"),
    ] {
        cases.push(format!(
            "INSERT INTO users (id, username, password, quota) VALUES (1, 'budi', 'HASH', 5);
             INSERT INTO tokens (user_id, name, `key`, {columns}) VALUES (1, 'k', '{}', {values})",
            letters('a')
        ));
    }
    let mut taken = 0;
    for sql in cases {
        let shop = Shop::new();
        if import(&shop, small_gateway(&shop, &sql), true).await.is_ok() {
            taken += 1;
            shop.db.is_sound().await;
            let keys = shop.db.read(|c| facts::keys(c, blance_common::UserId(1))).await;
            assert!(keys.iter().all(|key| serde_json::to_string(key).is_ok()), "{sql}");
        } else {
            assert_eq!(rows(&shop).await, 0, "{sql}");
        }
    }
    assert!(taken >= 10, "{taken}");
}

/// The three sums compare what was read, so they do not show that a part of the file cannot be read.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_damaged_file_is_refused_and_one_of_many_imports_counts() {
    let shop = std::sync::Arc::new(Shop::new());
    let many: String = (1..=300)
        .map(|n| {
            format!("INSERT INTO users (id, username, password, quota) VALUES ({n}, 'user{n}', 'HASH', 500000);\n")
        })
        .collect();
    let path = small_gateway(&shop, &many);
    let good = std::fs::read(&path).unwrap();
    let (mut refused, mut dice) = (0, 12_345u64);
    for round in 0..60u64 {
        let mut bytes = good.clone();
        dice = dice.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(round);
        let at = usize::try_from(dice >> 20).unwrap() % bytes.len();
        if round % 3 == 0 {
            bytes.truncate(at.max(1));
        } else {
            let end = (at + 64).min(bytes.len());
            bytes[at..end].fill(0xff);
        }
        let damaged = shop.db.folder().join("damaged.db");
        std::fs::write(&damaged, &bytes).unwrap();
        match import(&shop, damaged, false).await {
            Err(_) => refused += 1,
            Ok(report) => assert_eq!(report.accounts.new, 300, "round {round}"),
        }
    }
    assert!(refused > 20, "{refused}");
    let calls: Vec<_> = (0..8)
        .map(|_| {
            let (shop, path) = (shop.clone(), path.clone());
            tokio::spawn(async move { import(&shop, path, true).await.is_ok() })
        })
        .collect();
    let mut done = 0;
    for call in calls {
        done += u32::from(call.await.unwrap());
    }
    assert_eq!((done, shop.db.one::<i64>("SELECT count(*) FROM users").await), (1, 300));
}
