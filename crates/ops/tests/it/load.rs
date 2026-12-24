//! The pages with 100.000 customers and 200.000 requests. Prints the time of each.

use std::time::Instant;

use blance_testkit::TestDb;

use crate::console::{Console, Setup};

#[tokio::test(flavor = "multi_thread")]
#[ignore = "it measures, and takes a minute: --run-ignored only"]
async fn pages_are_fast_with_a_hundred_thousand_customers() {
    let begin = Instant::now();
    let db = TestDb::new();
    db.large(20_000).await;
    println!("large: {:?}", begin.elapsed());
    let n = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 100000)";
    let now = db.store.now().get();
    for sql in [
        format!("{n} INSERT INTO users (id, public_id, username, country, created_at, last_sign_in_at)
             SELECT 1000 + i, printf('usr_%016d', i), printf('kunde-%06d', i), 'ID', {now} - i * 20000, {now} - i * 1000 FROM n"),
        format!("{n} INSERT INTO wallets (user_id, balance) SELECT 1000 + i, (i % 1000) * 1000000 FROM n"),
        format!("{n} INSERT INTO usage_hours (user_id, hour, key_id, model_id, provider_id, requests, cost)
             SELECT 1000 + i, ({now} / 3600000 - d.d * 71) * 3600000, 1, 1, 1, 3, 1000000 * i FROM n,
             (SELECT 0 AS d UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3 UNION ALL SELECT 4) d"),
        format!("{n} INSERT INTO ledger (user_id, at, kind, amount, balance_after, ref, actor)
             SELECT 1000 + i, {now} - 1000 * (100000 - i), 'topup', 1000000, 1000000, 'x' || i, 'payment:tripay' FROM n"),
        format!("{n} INSERT INTO orders (id, user_id, method, provider, provider_mode, channel, rupiah, state, provider_ref, created_at, updated_at, expires_at)
             SELECT 'TU-20261222-' || char(65+(i/32768)%8) || char(65+(i/4096)%8) || char(65+(i/512)%8) || char(65+(i/64)%8) || char(65+(i/8)%8) || char(65+(i/1)%8), 1000 + i, 'bank', 'tripay', 'sandbox', 'QRIS2', 50000, CASE i % 3 WHEN 0 THEN 'failed' WHEN 1 THEN 'expired' ELSE 'pending' END, 'r' || i, {now} - i * 1000, {now} - i * 1000, {now} + 1000000 FROM n"),
    ] {
        db.sql(sql).await;
    }
    println!("customers: {:?}", begin.elapsed());
    let columns: String = db.one("SELECT group_concat(name, ', ') FROM pragma_table_info('requests') WHERE name NOT IN ('id', 'public_id', 'started_at')").await;
    for round in 0..9 {
        db.sql(format!("INSERT INTO requests (public_id, started_at, {columns}) SELECT printf('req_%08d%08d', {round}, id), started_at + {round} + 1, {columns} FROM requests WHERE id <= 20000 AND state <> 'running'")).await;
    }
    println!("requests: {:?} {}", begin.elapsed(), db.one::<i64>("SELECT count(*) FROM requests").await);
    db.sql("ANALYZE").await;
    let console = Console::on(db, Setup::default()).await;
    let ayu = console.person("rina", blance_accounts::Role::Owner).await;
    println!("ready: {:?}", begin.elapsed());
    let paths = [
        "/me",
        "/",
        "/customers",
        "/customers?order=balance",
        "/customers?order=spent",
        "/customers?order=last_sign_in",
        "/customers?view=active",
        "/customers?page=2000",
        "/customers?q=kunde-0",
        "/customers/usr_0000000000000042",
        "/money",
        "/money?state=expired",
        "/money?q=kunde-000042",
        "/money?q=nobody",
        "/money/margin",
        "/money/unknown",
        "/log",
        "/log?days=30",
        "/log?days=30&state=failed",
        "/log?days=30&cause=never_seen",
        "/log?days=30&q=kunde-000042",
        "/log?days=30&provider=2&model=gpt-5",
        "/log/credit",
        "/log/audit",
        "/log/audit?check=yes",
        "/find?q=kunde",
        "/find?q=nothing-like-this",
        "/service/health",
        "/service/models",
        "/service/providers",
        "/service/providers/1",
    ];
    let only = std::env::var("ONLY").unwrap_or_default();
    for path in paths.into_iter().filter(|p| only.is_empty() || only.split(',').any(|o| p.starts_with(o))) {
        let mut times = Vec::new();
        let mut size = 0;
        let mut status = 0;
        for _ in 0..3 {
            let at = Instant::now();
            let answer = ayu.get(path).await;
            times.push(at.elapsed().as_millis());
            (size, status) = (answer.html.len(), answer.status);
        }
        times.sort_unstable();
        println!("{:>6} ms  {:>7} B {status} {path}", times[1], size);
    }
}
