//! The model API in a process of its own, with a second port that tells how it is doing. Its database lies on a real disk
//! (`TMPDIR` says where), because every request waits for one commit.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use axum::routing::get;
use axum::{Json, Router};
use blance_money::Micros;
use blance_relay::listen::{Limits, Listening};
use blance_relay::{Config, Relay, routes};
use blance_testkit::TestDb;
use rustls::RootCertStore;
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject as _;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::net::TcpListener;

/// How the server is doing.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Stats {
    /// Bytes that are alive.
    pub heap: i64,
    pub tasks: i64,
    /// Open descriptors.
    pub files: usize,
    /// Kilobytes the system has given.
    pub resident_kb: u64,
    pub cpu_ms: f64,
    pub in_flight: usize,
    pub holds: i64,
    /// Our own time before a request leaves, of the requests since somebody last looked: the median, 95 % and 99 % of them,
    /// in microseconds.
    pub own: [i64; 3],
}

impl Stats {
    pub fn resident_mb(&self) -> f64 {
        self.resident_kb as f64 / 1_024.0
    }

    pub fn own(&self) -> String {
        let [median, most, nearly_all] = self.own.map(|micros| micros as f64 / 1e3);
        format!("{median:.2} / {most:.2} / {nearly_all:.2} ms")
    }

    async fn read(db: &TestDb, relay: &Arc<Relay>) -> Self {
        static SEEN: AtomicI64 = AtomicI64::new(0);
        let since = SEEN.swap(db.one("SELECT coalesce(max(id), 0) FROM requests").await, Ordering::Relaxed);
        let own = db.read(move |c| {
            let sql = "SELECT core_us FROM requests WHERE id > ?1 AND core_us IS NOT NULL ORDER BY core_us";
            Ok(c.prepare(sql)?.query_map([since], |r| r.get(0))?.collect::<Result<Vec<i64>, _>>()?)
        });
        let own = own.await;
        let at = |percent: usize| own.get(own.len() * percent / 100).copied().unwrap_or(0);
        // The allocator counts anew when it is asked to.
        tikv_jemalloc_ctl::epoch::advance().unwrap();
        let heap = tikv_jemalloc_ctl::stats::allocated::read().unwrap();
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let resident = status.lines().find_map(|line| line.strip_prefix("VmRSS:")).unwrap();
        let clock = std::fs::read_to_string("/proc/self/stat").unwrap();
        // User and system time are the 14th and 15th field, in hundredths of a second. The second one is the name.
        let ticks: f64 = clock
            .rsplit(')')
            .next()
            .unwrap()
            .split_whitespace()
            .skip(11)
            .take(2)
            .map(|t| t.parse::<f64>().unwrap())
            .sum();
        Self {
            heap: i64::try_from(heap).unwrap(),
            tasks: i64::try_from(tokio::runtime::Handle::current().metrics().num_alive_tasks()).unwrap(),
            files: std::fs::read_dir("/proc/self/fd").unwrap().count(),
            resident_kb: resident.trim().trim_end_matches(" kB").trim().parse().unwrap(),
            cpu_ms: ticks * 10.0,
            in_flight: relay.in_flight(),
            holds: db.one("SELECT count(*) FROM holds").await,
            own: [at(50), at(95), at(99)],
        }
    }
}

/// Runs until the process is killed.
pub async fn run() {
    let read = |name: &str| std::env::var(name).unwrap();
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from_pem_slice(read("SPEED_CA").as_bytes()).unwrap()).unwrap();
    let db = TestDb::on_disk();
    db.write(|tx| {
        for (name, value) in [("limits.per_minute", 1_000_000), ("limits.running", 4_000)] {
            blance_store::settings::set(tx, name, &json!(value), "speed").unwrap();
        }
        Ok(())
    })
    .await;
    let plain = db.provider_with("Plain", |new| new.base_url = read("SPEED_PLAIN")).await;
    let secure = db
        .provider_with("Secure", |new| (new.base_url, new.secret) = (read("SPEED_SECURE"), read("SPEED_SECURE_KEY")))
        .await;
    for (slug, provider) in [("paced", plain), ("fast", plain), ("held", secure), ("left", secure), ("flood", secure)] {
        db.model_with(slug, provider, |new| (new.context_tokens, new.max_output) = (1_000_000, 200_000)).await;
    }
    let buyer = db.customer_with("ann", |new| new.credit = Micros::rupiah(900_000_000)).await;
    let key = db.key_with(&buyer, |key| key.cap = Micros::rupiah(900_000_000)).await;

    let config = Config::default().trusting_this_machine().with_roots(roots);
    let relay = Relay::new(config, db.store.clone()).unwrap();
    relay.start().await.unwrap();
    let listener = async || TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let door = Listening::start(listener().await, routes(relay.clone()), Limits::default()).unwrap();
    let (db, asked) = (Arc::new(db), relay.clone());
    let stats = Router::new().route(
        "/",
        get(move || {
            let (db, relay) = (db.clone(), asked.clone());
            async move { Json(Stats::read(&db, &relay).await) }
        }),
    );
    let stats = Listening::start(listener().await, stats, Limits::default()).unwrap();
    println!(
        "{}",
        json!({"door": door.addr().to_string(), "stats": format!("http://{}/", stats.addr()), "key": key.secret.expose()})
    );
    std::future::pending::<()>().await;
}
