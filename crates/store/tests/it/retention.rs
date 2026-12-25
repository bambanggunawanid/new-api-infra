//! What is deleted when (80-server.md 2, 35-security.md 9), and that nobody waits for it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use blance_common::{Ms, UserId};
use blance_store::throttles::{self, Rule};
use blance_store::{StoreError, Tx, ledger, purge};

use crate::common::*;

/// Every table of 80-server.md 2 and 35-security.md 9, one row just old enough and one a moment too young.
#[tokio::test]
async fn security_9_every_kind_of_row_goes_at_its_time() {
    let day = 86_400_000i64;
    let now = Ms::new(1_798_009_200_000);
    for (table, days, sql) in [
        (
            "signups",
            7,
            "INSERT INTO signups (id, username, email_enc, email_key, password_enc, country, account_kind, restricted_owner, terms_version, privacy_version, email_taken, code_hash, code_sent_at, ip, created_at, expires_at) VALUES (?1, 'u', x'', x'', x'', 'ID', 'person', 0, '1', '1', 0, x'', 0, '', 0, ?1)",
        ),
        (
            "email_proofs",
            7,
            "INSERT INTO email_proofs (id, user_id, purpose, email_enc, email_key, secret_hash, created_at, expires_at) VALUES (?1, 1, 'change', x'', x'', cast(?1 AS BLOB), 0, ?1)",
        ),
        (
            "password_resets",
            7,
            "INSERT INTO password_resets (secret_hash, user_id, ip, created_at, expires_at) VALUES (cast(?1 AS BLOB), 1, '', 0, ?1)",
        ),
        (
            "sign_in_challenges",
            7,
            "INSERT INTO sign_in_challenges (secret_hash, subject, subject_id, created_at, expires_at) VALUES (cast(?1 AS BLOB), 'user', 1, 0, ?1)",
        ),
        ("throttles", 2, "INSERT INTO throttles (bucket, fails, window_at) VALUES (?1, 1, ?1)"),
        (
            "device_requests",
            90,
            "INSERT INTO device_requests (id, flow, client, scopes, device_name, ip, state, created_at, expires_at) VALUES (?1, 'code', 'blance-cli', '[]', 'd', '', 'expired', 0, ?1)",
        ),
        (
            "sessions",
            90,
            "INSERT INTO sessions (id, user_id, cur_hash, created_at, rotated_at, last_seen_at, expires_at, auth_at, method, ended_at) VALUES (?1, 1, randomblob(32), 0, 0, 0, 9e15, 0, 'password', ?1)",
        ),
        (
            "operator_sessions",
            90,
            "INSERT INTO operator_sessions (id, operator_id, cur_hash, created_at, rotated_at, last_seen_at, expires_at, auth_at, tailnet_ip) VALUES (?1, 1, randomblob(32), 0, 0, 0, ?1, 0, '')",
        ),
        ("security_events", 90, "INSERT INTO security_events (user_id, at, kind) VALUES (1, ?1, 'x')"),
        (
            "telegram_links",
            90,
            "INSERT INTO telegram_links (public_id, user_id, state, created_at, ended_at) VALUES (?1, 1, 'ended', 0, ?1)",
        ),
        (
            "devices",
            90,
            "INSERT INTO devices (public_id, user_id, client, flow, name, scopes, created_at, last_seen_at, expires_at, ended_at) VALUES (?1, 1, 'blance-cli', 'code', 'erased', '[]', 0, 9e15, 9e15, ?1)",
        ),
        (
            "refusals",
            90,
            "INSERT INTO refusals (user_id, hour, key_id, code, first_at, last_at, http_status, last_request) VALUES (1, ?1, 1, 'x', 0, 0, 402, 'r')",
        ),
        (
            "order_payloads",
            400,
            "INSERT INTO order_payloads (order_id, provider, at, kind, body) VALUES ('x', 'tripay', ?1, 'callback', '')",
        ),
        (
            "outbox",
            30,
            "INSERT INTO outbox (public_id, channel, kind, dedupe_key, state, next_at, not_after, created_at) VALUES (?1, 'email', 'x', ?1, 'sent', 0, 0, ?1)",
        ),
        (
            "once",
            1,
            "INSERT INTO once (scope, actor, token, body_hash, answer, at) VALUES ('s', 'a', randomblob(32), randomblob(32), 'x', ?1)",
        ),
        ("signals", 1, "INSERT INTO signals (at, kind, target) VALUES (?1, 'all', '')"),
        ("minutes", 30, "INSERT INTO minutes (at, name, value) VALUES (?1, 'x', 1)"),
        (
            "barred",
            0,
            "INSERT INTO barred (value_hash, kind, reason, created_at, delete_after) VALUES (cast(?1 AS BLOB), 'email', 'x', 0, ?1)",
        ),
    ] {
        let db = Db::shop().await;
        db.write(move |tx| {
            tx.execute(
                "INSERT INTO operators (id, name, role, state, created_at) VALUES (1, 'rina', 'owner', 'active', 0)",
                (),
            )?;
            let edge = now.get() - days * day;
            for time in [edge, edge - 1] {
                tx.execute(sql, [time])?;
            }
            Ok(())
        })
        .await;
        let purged = purge::run(&db.store).await.unwrap();
        assert_eq!(purged, [(table, 1)]);
        let left: i64 =
            db.read(move |c| Ok(c.query_row(&format!("SELECT count(*) FROM {table}"), (), |r| r.get(0))?)).await;
        assert_eq!(left, 1, "{table}");
        assert!(purge::run(&db.store).await.unwrap().is_empty());
        db.is_sound().await;
    }
}

#[tokio::test]
async fn security_9_addresses_of_requests_go_after_90_days_and_devices_that_made_keys_stay() {
    let db = Db::shop().await;
    for _ in 0..3 {
        db.request(1).await;
        db.clock.advance(DAY);
    }
    db.sql("INSERT INTO devices (id, public_id, user_id, client, flow, name, scopes, created_at, last_seen_at, expires_at, ended_at, created_ip, last_ip) VALUES (1, 'dev_x', 1, 'blance-cli', 'code', 'laptop', '[]', 0, 0, 0, 5, '203.0.113.7', '203.0.113.7')").await;
    db.sql("UPDATE api_keys SET device_id = 1 WHERE id = 1").await;
    let with_address = async || db.one::<i64>("SELECT count(*) FROM requests WHERE ip IS NOT NULL").await;
    let purged = purge::run(&db.store).await.unwrap();
    assert_eq!(purged, [("device_addresses", 1)]);
    db.clock.advance(DAY * 88 + Duration::from_secs(1));
    assert_eq!(purge::run(&db.store).await.unwrap(), [("request_addresses", 2)]);
    assert_eq!(with_address().await, 1);
    db.clock.advance(DAY);
    assert_eq!(purge::run(&db.store).await.unwrap(), [("request_addresses", 1)]);
    assert_eq!((with_address().await, db.one::<i64>("SELECT count(*) FROM requests").await), (0, 3));
    db.is_sound().await;
}

#[tokio::test]
async fn a_blocked_bucket_outlives_its_window() {
    let db = Db::empty();
    db.write(|tx| {
        let long = Rule { most: 1, window: Duration::from_secs(60), block: DAY * 5 };
        throttles::fail(tx, "a", long)
    })
    .await;
    db.clock.advance(DAY * 4);
    assert!(purge::run(&db.store).await.unwrap().is_empty());
    db.clock.advance(DAY * 4);
    assert_eq!(purge::run(&db.store).await.unwrap(), [("throttles", 1)]);
}

/// 80-server.md 2 and 35-security.md 9: addresses of devices go 90 days after their end. Most devices end by expiring.
#[tokio::test]
async fn security_9_a_device_that_expired_loses_its_addresses_and_its_name() {
    let db = Db::shop().await;
    db.write(|tx| {
        Ok(tx.execute(
            "INSERT INTO devices (public_id, user_id, client, flow, name, scopes, token_hash, created_at, created_ip,
                                  last_seen_at, last_ip, expires_at)
             VALUES ('dev_1', 1, 'blance-cli', 'browser', 'laptop of rina', '[]', x'01', ?1, '198.18.0.1', ?1,
                     '198.18.0.2', ?2)",
            (tx.now(), tx.now().plus(DAY * 365)),
        )?)
    })
    .await;
    // A key names it, so its row stays.
    db.sql("UPDATE api_keys SET device_id = 1 WHERE id = 1").await;
    // Nobody has used it: it ended after 90 days, long before its time was up.
    db.clock.advance(DAY * 180);
    assert!(purge::run(&db.store).await.unwrap().is_empty());
    db.clock.advance(MINUTE);
    assert_eq!(purge::run(&db.store).await.unwrap(), [("device_addresses", 1)]);
    let sql = "SELECT count(*) FROM devices WHERE created_ip IS NULL AND last_ip IS NULL AND name = 'erased'";
    assert_eq!(db.one::<i64>(sql).await, 1);
    // One that is in use all the time ends when its time is up.
    db.sql("UPDATE devices SET created_ip = 'x', last_seen_at = expires_at").await;
    db.clock.advance(DAY * (365 + 90 - 180) - MINUTE);
    assert!(purge::run(&db.store).await.unwrap().is_empty());
    db.clock.advance(MINUTE);
    db.sql("UPDATE api_keys SET device_id = NULL").await;
    assert_eq!(purge::run(&db.store).await.unwrap(), [("devices", 1)]);
}

/// More rows than one portion, and more than one search finds at once.
#[tokio::test(flavor = "multi_thread")]
async fn security_9_a_long_backlog_goes_in_one_run() {
    let db = Db::shop().await;
    db.sql(
        "WITH RECURSIVE s(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM s WHERE i < 21000)
         INSERT INTO minutes (at, name, value) SELECT i, 'x', 1 FROM s",
    )
    .await;
    // All of the same moment, so that a portion ends in the middle of them.
    requests(&db, 1_300, DAY * 91, 0).await;
    let purged = purge::run(&db.store).await.unwrap();
    assert_eq!(purged, [("minutes", 21_000), ("request_addresses", 1_300)]);
    assert_eq!(db.one::<i64>("SELECT count(*) FROM requests WHERE ip IS NOT NULL").await, 0);
    assert!(purge::run(&db.store).await.unwrap().is_empty());
}

fn count_of(bytes: &[u8], mark: &[u8]) -> usize {
    bytes.windows(mark.len()).filter(|w| *w == mark).count()
}

/// "After erasure and a checkpoint a byte search of the file finds no name, address, phone or IP."
async fn erase_two_of_three(customers: i64) {
    let db = Db::shop().await;
    // Rows of many sizes, written in an order that splits pages of tables and of the indexes of names and addresses.
    for part in 0..10i64 {
        db.write(move |tx| {
            for i in 0..customers / 10 {
                let n = (part * customers / 10 + i) * 7_919 % customers + 100;
                let mark = if n % 3 == 0 { "stays" } else { "goner" };
                let pad = "p".repeat(usize::try_from(n * 31 % 180).unwrap());
                tx.execute(
                    "INSERT INTO users (id, public_id, username, remark, created_at) VALUES (?1, ?2, ?3, ?4, 1)",
                    (n, format!("usr_{n}"), format!("{mark}-name-{n}"), format!("{mark}-remark-{pad}")),
                )?;
                tx.execute("INSERT INTO wallets (user_id) VALUES (?1)", [n])?;
                tx.execute(
                    "INSERT INTO notes (user_id, at, text) VALUES (?1, 1, ?2)",
                    (n, format!("{mark}-note-{pad}{pad}")),
                )?;
                tx.execute(
                    "INSERT INTO security_events (user_id, at, kind, ip, user_agent) VALUES (?1, 1, 'x', ?2, ?3)",
                    (n, format!("{mark}-ip-{n}"), format!("{mark}-agent-{pad}")),
                )?;
                tx.execute(
                    "INSERT INTO requests (public_id, user_id, key_id, model_id, provider_id, price_id, endpoint, streamed,
                        started_at, state, hold_first, hold_last, ip, country, client)
                     VALUES (?1, ?2, 1, 1, 1, 1, 'messages', 1, ?3, 'failed', 0, 0, ?4, 'ID', ?5)",
                    (format!("req_{n}"), n, tx.now().minus(DAY).get() - n * 1000, format!("{mark}-ip-{n}"), format!("{mark}-{pad}")),
                )?;
                // Some leave at once, so pages are changed again and again.
                if mark == "goner" && i % 2 == 0 {
                    erase(tx, n)?;
                }
            }
            Ok(())
        })
        .await;
    }
    for n in (100..customers + 100).rev().filter(|n| n % 3 != 0) {
        if n % 500 == 1 {
            db.store.checkpoint().await.unwrap();
        }
        db.write(move |tx| erase(tx, n)).await;
    }
    assert!(db.store.checkpoint().await.unwrap());
    let file = std::fs::read(&db.path).unwrap();
    let wal = std::fs::read(db.path.with_extension("db-wal")).unwrap_or_default();
    let (gone, stays) = (count_of(&file, b"goner"), count_of(&file, b"stays"));
    println!("file {} bytes, log {} bytes, goner {gone}, stays {stays}", file.len(), wal.len());
    for kind in ["name", "remark", "note", "ip", "agent", "p"] {
        println!("  goner-{kind}: {}", count_of(&file, format!("goner-{kind}").as_bytes()));
    }
    assert!(stays > 0);
    assert_eq!((gone, wal.len()), (0, 0));
}

#[tokio::test]
async fn security_9_nothing_personal_stays_in_the_file() {
    erase_two_of_three(1_500).await;
}

#[tokio::test]
#[ignore = "takes a minute"]
async fn security_9_nothing_personal_stays_in_a_large_file() {
    erase_two_of_three(15_000).await;
}

fn erase(tx: &Tx, n: i64) -> Result<(), StoreError> {
    tx.execute("UPDATE users SET username = 'erased-' || id, remark = '', state = 'erased' WHERE id = ?1", [n])?;
    tx.execute("UPDATE notes SET text = '' WHERE user_id = ?1", [n])?;
    tx.execute("DELETE FROM security_events WHERE user_id = ?1", [n])?;
    tx.execute("UPDATE requests SET ip = NULL, client = NULL, country = NULL WHERE user_id = ?1", [n])?;
    Ok(())
}

/// Writes one empty transaction after the other and keeps the longest wait.
fn pulse(db: &Db) -> (Arc<AtomicBool>, tokio::task::JoinHandle<Duration>) {
    let (stop, store) = (Arc::new(AtomicBool::new(false)), db.store.clone());
    let flag = stop.clone();
    let task = tokio::spawn(async move {
        let mut longest = Duration::ZERO;
        while !flag.load(Ordering::Relaxed) {
            let start = Instant::now();
            store.write(|_| Ok::<_, StoreError>(())).await.unwrap();
            longest = longest.max(start.elapsed());
            tokio::time::sleep(Duration::from_micros(500)).await;
        }
        longest
    });
    (stop, task)
}

async fn requests(db: &Db, count: i64, age: Duration, step_ms: i64) {
    for part in 0..(count + 99_999) / 100_000 {
        let n = 100_000.min(count - part * 100_000);
        db.write(move |tx| {
            let first = tx.now().minus(age).get() - (part + 1) * 100_000 * step_ms;
            Ok(tx.execute(
                "WITH RECURSIVE s(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM s WHERE i + 1 < ?1)
                 INSERT INTO requests (public_id, user_id, key_id, model_id, provider_id, price_id, endpoint, streamed,
                    started_at, ended_at, state, hold_first, hold_last, ip, country, client, tokens_plain)
                 SELECT 'req_' || hex(randomblob(8)), 1, 1, 1, 1, 1, 'messages', 1, ?2 + i * ?3, ?2 + i * ?3 + 900, 'failed',
                    5, 5, '198.18.0.1', 'ID', 'claude-code', 0 FROM s",
                (n, first, step_ms),
            )?)
        })
        .await;
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement"]
async fn measure_removing_addresses_does_not_stop_the_writer() {
    let mut worst = Duration::ZERO;
    for count in [50_000i64, 100_000, 200_000] {
        let db = Db::shop().await;
        // One busy hour that has just become 90 days old.
        requests(&db, count, DAY * 90 + MINUTE, 3_600_000 / count).await;
        let (stop, task) = pulse(&db);
        let start = Instant::now();
        let gone = purge::run(&db.store).await.unwrap();
        let took = start.elapsed();
        stop.store(true, Ordering::Relaxed);
        let longest = task.await.unwrap();
        println!("{count} requests: purge {took:?}, longest wait of a write {longest:?}, {gone:?}");
        worst = worst.max(longest);
    }
    assert!(worst < Duration::from_millis(50), "{worst:?}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement"]
async fn measure_a_purge_with_nothing_to_do_does_not_stop_the_writer() {
    let db = Db::shop().await;
    let series = "WITH RECURSIVE s(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM s WHERE i < 1000000)";
    let first = Instant::now();
    db.write(move |tx| {
        let at = tx.now().get();
        tx.execute_batch(&format!(
            "{series} INSERT INTO refusals (user_id, hour, key_id, code, model, count, first_at, last_at, http_status, last_request)
               SELECT i % 5000, {at} - i, 1, 'x', '', 1, 1, 1, 402, 'req_0123456789abcdef' FROM s;
             {series} INSERT INTO outbox (public_id, channel, user_id, kind, dedupe_key, state, next_at, not_after, created_at)
               SELECT 'out_' || i, 'email', 1, 'low_balance', 'low:usr_0123456789abcdef:' || i || '|mail', 'sent', {at}, {at}, {at} FROM s WHERE i <= 300000;
             {series} INSERT INTO security_events (user_id, at, kind, ip, user_agent)
               SELECT 1, {at} - i, 'sign_in', '203.0.113.7', 'Mozilla/5.0' FROM s;"
        ))?;
        Ok(())
    })
    .await;
    println!("made in {:?}", first.elapsed());
    db.store.checkpoint().await.unwrap();
    let (stop, task) = pulse(&db);
    let start = Instant::now();
    let gone = purge::run(&db.store).await.unwrap();
    let took = start.elapsed();
    stop.store(true, Ordering::Relaxed);
    let longest = task.await.unwrap();
    println!("nothing old in 1M refusals, 1M events, 300k notices: {took:?}, longest wait {longest:?}, {gone:?}");
    let start = Instant::now();
    db.read(|c| blance_store::outbox::state_of(c, UserId(2), blance_shapes::NoticeKind::SignupCode)).await;
    println!("state_of of a customer without notices: {:?}", start.elapsed());
    assert!(longest < Duration::from_millis(50), "{longest:?}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement"]
async fn measure_ended_devices_do_not_stop_the_writer() {
    let db = Db::shop().await;
    db.write(|tx| {
        let at = tx.now().minus(DAY * 100).get();
        tx.execute_batch(&format!(
            "WITH RECURSIVE s(i) AS (SELECT 2 UNION ALL SELECT i + 1 FROM s WHERE i < 30000)
             INSERT INTO api_keys (id, public_id, user_id, name, lookup_hash, secret_enc, shown_prefix, shown_last4, cap,
                                   period_start, created_at, updated_at)
             SELECT i, 'key_' || i, 1, 'app', randomblob(32), randomblob(90), 'sk-blc-7Kq2', 'abcd', 1000000, 1, 1, 1 FROM s;
             WITH RECURSIVE s(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM s WHERE i < 500)
             INSERT INTO devices (public_id, user_id, client, flow, name, scopes, created_at, last_seen_at, expires_at, ended_at)
             SELECT 'dev_' || i, 1, 'blance-cli', 'code', 'laptop', '[]', 1, 1, {at}, {at} FROM s;"
        ))?;
        Ok(())
    })
    .await;
    let (stop, task) = pulse(&db);
    let start = Instant::now();
    let gone = purge::run(&db.store).await.unwrap();
    let took = start.elapsed();
    stop.store(true, Ordering::Relaxed);
    let longest = task.await.unwrap();
    println!("500 ended devices beside 30.000 keys: {took:?}, longest wait of a write {longest:?}, {gone:?}");
    assert!(longest < Duration::from_millis(50), "{longest:?}");
}

/// The hourly totals of requests that were written without the ledger.
async fn totals(db: &Db) {
    db.sql(
        "INSERT INTO usage_hours (user_id, hour, key_id, model_id, provider_id, requests, failed)
         SELECT user_id, started_at - started_at % 3600000, key_id, model_id, provider_id, count(*), count(*)
         FROM requests GROUP BY 1, 2, 3, 4, 5",
    )
    .await;
}

fn memory(name: &str) -> i64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with(name)).unwrap();
    line.split_whitespace().nth(1).unwrap().parse::<i64>().unwrap() / 1024
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement"]
async fn measure_the_check_of_a_million_requests() {
    let db = Db::shop().await;
    requests(&db, 1_000_000, DAY, 1_000).await;
    totals(&db).await;
    db.store.checkpoint().await.unwrap();
    std::fs::write("/proc/self/clear_refs", "5").unwrap();
    let before = memory("VmRSS");
    let start = Instant::now();
    let violations = db.read(ledger::check).await;
    println!(
        "check: {:?}, memory {before} MB before, {} MB at most, {} violations",
        start.elapsed(),
        memory("VmHWM"),
        violations.len()
    );
    assert!(violations.is_empty());
    // A lowered limit asks for the newest finished answer among 500.
    let mut times = Vec::new();
    for _ in 0..200 {
        let start = Instant::now();
        let r = db.hold(output(128_000)).await;
        times.push(start.elapsed());
        db.spend(r.request, 1).await;
    }
    times.sort();
    println!("reserve with a lowered limit: median {:?}, p99 {:?}", times[100], times[197]);
    let growth = memory("VmHWM") - before;
    assert!(growth < 100, "the nightly check takes {growth} MB for a million requests");
}

/// The nightly check of thirteen months of a small service.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement"]
async fn measure_the_memory_of_the_check_does_not_grow() {
    let db = Db::shop().await;
    requests(&db, 4_000_000, DAY, 1_000).await;
    totals(&db).await;
    db.store.checkpoint().await.unwrap();
    std::fs::write("/proc/self/clear_refs", "5").unwrap();
    let before = memory("VmRSS");
    let start = Instant::now();
    assert!(db.read(ledger::check).await.is_empty());
    let most = memory("VmHWM");
    println!("4M requests: {:?}, {before} MB before, {most} MB at most", start.elapsed());
    assert!(most - before < 100);
}
