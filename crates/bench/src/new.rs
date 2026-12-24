//! Our own server: the finished program with its database on the real disk, as [`blance_e2e::Stack`] starts it.

use std::time::{Duration, Instant, SystemTime};

use blance_e2e::{Person, Plan, Slot, Stack};
use blance_money::Micros;
use blance_testkit::TestKey;
use serde_json::json;

use crate::customers::Door;
use crate::process::Process;

/// The service without its edge: customers come to the servers themselves, as they come to the old gateway.
pub fn plan() -> Plan {
    // `:0` becomes the port that a server gets (80-server.md 5).
    let own = [("SITE_URL", "http://localhost:0"), ("API_URL", "http://127.0.0.1:0")];
    Plan {
        on_disk: true,
        moves_time: false,
        mail: false,
        crypto: false,
        bank: "none",
        settings: own.map(|(name, value)| (name, value.to_owned())).to_vec(),
        ..Plan::default()
    }
}

/// Customers with Rp 10 million each and a key with a cap. The usual limits a minute are for people, not for this.
pub async fn customers(stack: &Stack, count: usize) -> Vec<(Person, TestKey)> {
    for (key, value) in
        [("limits.per_minute", 1_000_000), ("limits.running", 10_000), ("limits.count_per_minute", 100_000)]
    {
        stack.set(key, json!(value)).await;
    }
    let mut all = Vec::new();
    for number in 0..count {
        let person = stack.customer_with_credit(&format!("customer{number}"), 10_000_000).await;
        let key = stack.db.key_with(&person.buyer, |new| new.cap = Micros::rupiah(9_000_000)).await;
        all.push((person, key));
    }
    all
}

pub struct New {
    pub stack: Stack,
    pub door: Door,
    pub start: Duration,
}

impl New {
    pub async fn start(maker: &str, count: usize) -> Self {
        let stack = plan().prepare().await;
        let provider = stack.db.provider("Bench", maker, "sk-maker").await;
        stack.db.model("bench-1", provider).await;
        let keys: Vec<String> =
            customers(&stack, count).await.iter().map(|(_, key)| key.secret.expose().clone()).collect();
        let began = SystemTime::now();
        stack.start_in(Slot::Blue).await;
        // The harness looks now and then; the file says when the server was ready.
        let ready = std::fs::metadata(stack.folder().join("ready-1")).and_then(|file| file.modified()).unwrap();
        let api = stack.listeners(Slot::Blue)[0].clone();
        let asked = Instant::now();
        let http = reqwest::Client::builder().tls_certs_only([]).no_proxy().build().unwrap();
        let answer = http.get(format!("{api}/v1/models")).bearer_auth(&keys[0]).send().await.unwrap();
        assert_eq!(answer.status(), 200, "{}", answer.text().await.unwrap());
        let start = ready.duration_since(began).unwrap_or_default() + asked.elapsed();
        let process = Process(stack.process(Slot::Blue));
        let door = Door { name: "new", api, model: "bench-1".to_owned(), keys, process };
        Self { stack, door, start }
    }

    /// How many answers it has charged.
    pub async fn charged(&self) -> usize {
        self.stack.is_clean().await;
        let rows: i64 = self.stack.db.one("SELECT count(*) FROM requests WHERE state = 'ok' AND cost > 0").await;
        usize::try_from(rows).unwrap()
    }
}
