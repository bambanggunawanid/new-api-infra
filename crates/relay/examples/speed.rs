//! Measures the model API as customers use it: what it adds to an answer, how much it can do, what a running stream takes,
//! and whether everything comes back after a third of the customers have left early.
//!
//! ```text
//! cargo run --release -p blance-relay --example speed
//! ```
//!
//! The program starts itself a second time as the server; this process is the provider and all the customers. Every number
//! of the server is set beside the same load sent to the provider directly.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a measurement that fails should stop")]
#![allow(clippy::print_stdout, reason = "the numbers are the result")]
#![allow(clippy::cast_precision_loss, reason = "numbers for people")]

#[path = "speed/customers.rs"]
mod customers;
#[path = "speed/provider.rs"]
mod provider;
#[path = "speed/server.rs"]
mod server;

use std::io::{BufRead as _, BufReader};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use blance_testkit::{Answer, Gate, MockModel, TestCa, eventually};
use serde::Deserialize;

use customers::{Load, Result};
use server::Stats;

#[global_allocator]
static MEMORY: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

/// The server as a program of its own.
struct Server {
    child: Child,
    about: About,
}

/// What it says when it is ready.
#[derive(Deserialize)]
struct About {
    door: String,
    stats: String,
    key: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    fn start(plain: &str, secure: &MockModel) -> Self {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .env("SPEED_PLAIN", plain)
            .env("SPEED_SECURE", secure.url())
            .env("SPEED_SECURE_KEY", secure.key())
            .env("SPEED_CA", TestCa::shared().pem())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
        Self { child, about: serde_json::from_str(&line).unwrap() }
    }

    async fn stats(&self) -> Stats {
        reqwest::get(&self.about.stats).await.unwrap().json().await.unwrap()
    }

    fn load(&self, model: &'static str) -> Load {
        Load { door: self.about.door.clone(), key: self.about.key.clone(), model, ..Load::default() }
    }

    /// Waits until no request runs and everything is settled.
    async fn is_quiet(&self) -> Stats {
        eventually(Duration::from_secs(30), async || {
            let stats = self.stats().await;
            (stats.in_flight == 0 && stats.holds == 0).then_some(stats)
        })
        .await;
        // Closed connections of customers and their tasks go a moment later.
        tokio::time::sleep(Duration::from_millis(300)).await;
        self.stats().await
    }
}

fn main() {
    let threads = std::thread::available_parallelism().map_or(2, usize::from).clamp(2, 4);
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(threads).enable_all().build().unwrap();
    if std::env::var_os("SPEED_PLAIN").is_some() {
        runtime.block_on(server::run());
    } else {
        runtime.block_on(measure());
    }
}

async fn measure() {
    let plain = provider::start().await;
    let secure = MockModel::builder().tls().start().await;
    let server = Server::start(&format!("http://{plain}"), &secure);
    let direct = |model| Load { door: plain.to_string(), key: "none".to_owned(), model, ..Load::default() };

    println!("A. First byte after 300 ms, 100 events 10 ms apart");
    println!("{:<10} {:>25} {:>25} {:>17}", "ms", "first byte p50/p95/p99", "event p50/p95/p99", "whole p50/p99");
    // The first requests of a process are slower; nobody pays for them here.
    warm_up(&server, &direct).await;
    for (rate, clients, rounds) in [(20, 64, 2), (150, 256, 1)] {
        let paced = |load: Load| Load { clients, rate: Some(rate), seconds: 6, events: 100, ..load };
        let (mut without, mut with) = (Result::default(), Result::default());
        server.stats().await;
        for _ in 0..rounds {
            without.add(customers::run(paced(direct("paced"))).await);
            with.add(customers::run(paced(server.load("paced"))).await);
        }
        let own = server.stats().await;
        println!("{rate} requests a second; the server's own time before a request leaves: {}", own.own());
        println!("{:<10} {}", "direct", without.paced());
        println!("{:<10} {}", "server", with.paced());
        println!("{:<10} {}", "added", with.above(&mut without));
    }

    println!("\nB. 50 events without a pause; provider, customers and server share this machine");
    println!(
        "{:<10} {:>10} {:>22} {:>14} {:>12}",
        "clients", "requests/s", "first byte p50/p99", "CPU/request", "memory"
    );
    for clients in [1, 8, 64] {
        let before = server.stats().await;
        let mut result = customers::run(Load { clients, seconds: 3, events: 50, ..server.load("fast") }).await;
        let after = server.stats().await;
        let cpu = (after.cpu_ms - before.cpu_ms) / result.finished.max(1) as f64;
        let (rate, first) = (result.finished as f64 / result.seconds, result.first_byte());
        println!("{clients:<10} {rate:>10.0} {first:>22} {cpu:>11.2} ms {:>9.1} MB", after.resident_mb());
    }

    println!("\nC. 500 streams that wait for their next event, HTTP/2 over TLS to the provider");
    let start = server.is_quiet().await;
    let gate = Gate::new();
    let held = gate.clone();
    secure.when(move |ask| {
        let answer = match ask.body["model"].as_str()? {
            "held" => Answer::long(30).gate_after(10, &held),
            _ => Answer::long(20).gap(Duration::from_millis(5)),
        };
        Some(answer)
    });
    let holding =
        tokio::spawn(customers::run(Load { clients: 500, count: Some(500), events: 30, ..server.load("held") }));
    eventually(Duration::from_secs(20), async || gate.arrived() == 500).await;
    let during = server.stats().await;
    let each = (during.heap - start.heap) as f64 / 500.0 / 1_024.0;
    println!("{each:.1} KB of heap and {:.1} tasks for each stream", (during.tasks - start.tasks) as f64 / 500.0);
    gate.open();
    assert_eq!(holding.await.unwrap().finished, 500);

    println!("\nD. 10.000 requests, a third of the customers leave in the middle");
    println!("{:<18} {:>10} {:>7} {:>12} {:>12}", "", "live heap", "tasks", "descriptors", "resident");
    let show = |name: &str, stats: &Stats| {
        let heap = stats.heap as f64 / 1_048_576.0;
        println!("{name:<18} {heap:>7.2} MB {:>7} {:>12} {:>9.1} MB", stats.tasks, stats.files, stats.resident_mb());
    };
    show("start", &server.is_quiet().await);
    for round in 1..=4 {
        let load = Load { clients: 250, count: Some(2_500), leave_every: Some(3), events: 20, ..server.load("left") };
        let result = customers::run(load).await;
        assert_eq!(result.finished + result.left, 2_500, "{:?}", result.failed);
        show(&format!("after {}", round * 2_500), &server.is_quiet().await);
    }
}

async fn warm_up(server: &Server, direct: &impl Fn(&'static str) -> Load) {
    for load in [direct("fast"), server.load("fast"), server.load("left")] {
        customers::run(Load { clients: 16, count: Some(300), events: 20, ..load }).await;
    }
}
