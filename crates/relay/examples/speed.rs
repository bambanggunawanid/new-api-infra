//! Measures the model API as customers use it: what it adds to an answer, how much it can do, what a running stream takes,
//! and whether everything comes back after customers have left early or have stopped reading.
//!
//! ```text
//! cargo run --release -p blance-relay --example speed            all parts, about a minute and a half
//! cargo run --release -p blance-relay --example speed -- A E     only these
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
            .env("SPEED_PLAIN", format!("http://{plain}"))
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
        eventually(Duration::from_secs(90), async || {
            let stats = self.stats().await;
            stats.in_flight == 0 && stats.holds == 0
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
    let chosen: Vec<String> = std::env::args().skip(1).collect();
    let is_wanted = |part: &str| chosen.is_empty() || chosen.iter().any(|one| one.eq_ignore_ascii_case(part));
    let plain = provider::start().await.to_string();
    let secure = MockModel::builder().tls().start().await;
    if is_wanted("F") {
        crowds(&plain, &secure).await;
    }
    let server = Server::start(&plain, &secure);
    let direct = |model| Load { door: plain.clone(), key: "none".to_owned(), model, ..Load::default() };
    // The first requests of a process are slower; nobody pays for them here.
    for load in [direct("fast"), server.load("fast"), server.load("left")] {
        customers::run(Load { clients: 16, count: Some(300), events: 20, ..load }).await;
    }
    if is_wanted("A") {
        added(&server, direct).await;
    }
    if is_wanted("B") {
        throughput(&server).await;
    }
    if is_wanted("C") {
        streams(&server, &secure).await;
    }
    if is_wanted("D") {
        leavers(&server, &secure).await;
    }
    if is_wanted("E") {
        stalled(&server, &secure).await;
    }
}

async fn added(server: &Server, direct: impl Fn(&'static str) -> Load) {
    println!("\nA. First byte after 300 ms, 100 events 10 ms apart");
    println!("{:<10} {:>25} {:>25} {:>17}", "ms", "first byte p50/p95/p99", "event p50/p95/p99", "whole p50/p99");
    for (rate, clients, rounds) in [(20, 64, 2), (150, 256, 2)] {
        let paced = |load: Load| Load { clients, rate: Some(rate), seconds: 6, events: 100, ..load };
        let (mut without, mut with) = (Result::default(), Result::default());
        server.stats().await;
        for _ in 0..rounds {
            without.add(customers::run(paced(direct("paced"))).await);
            with.add(customers::run(paced(server.load("paced"))).await);
        }
        let own = server.stats().await.own();
        println!("{rate} requests a second; the server's own time before a request leaves, p50/p95/p99: {own}");
        println!("{:<10} {}", "direct", without.paced());
        println!("{:<10} {}", "server", with.paced());
        println!("{:<10} {}", "added", with.above(&mut without));
    }
}

async fn throughput(server: &Server) {
    println!("\nB. 50 events without a pause; provider, customers and server share this machine");
    let (first, cpu) = ("first byte p50/p99", "CPU/request");
    println!("{:<10} {:>10} {first:>22} {cpu:>14} {:>12}", "clients", "requests/s", "memory");
    for clients in [1, 8, 64] {
        let before = server.stats().await;
        let mut result = customers::run(Load { clients, seconds: 3, events: 50, ..server.load("fast") }).await;
        let after = server.stats().await;
        let cpu = (after.cpu_ms - before.cpu_ms) / result.finished.max(1) as f64;
        let (rate, first) = (result.finished as f64 / result.seconds, result.first_byte());
        println!("{clients:<10} {rate:>10.0} {first:>22} {cpu:>11.2} ms {:>9.1} MB", after.resident_mb());
    }
}

/// Heap for each of `count` requests, in KB.
fn each(during: &Stats, start: &Stats, count: f64) -> f64 {
    (during.heap - start.heap) as f64 / count / 1_024.0
}

async fn streams(server: &Server, secure: &MockModel) {
    println!("\nC. 500 streams that wait for their next event, HTTP/2 over TLS to the provider");
    let start = server.is_quiet().await;
    let gate = Gate::new();
    let held = gate.clone();
    secure.when(move |_| Some(Answer::long(30).gate_after(10, &held)));
    let load = Load { clients: 500, count: Some(500), events: 30, ..server.load("held") };
    let holding = tokio::spawn(customers::run(load));
    eventually(Duration::from_secs(20), async || gate.arrived() == 500).await;
    let during = server.stats().await;
    let (heap, tasks) = (each(&during, &start, 500.0), (during.tasks - start.tasks) as f64 / 500.0);
    println!("{heap:.1} KB of heap and {tasks:.1} tasks for each stream");
    gate.open();
    assert_eq!(holding.await.unwrap().finished, 500);
}

fn show(name: &str, stats: &Stats) {
    let heap = stats.heap as f64 / 1_048_576.0;
    println!("{name:<18} {heap:>7.2} MB {:>7} {:>12} {:>9.1} MB", stats.tasks, stats.files, stats.resident_mb());
}

async fn leavers(server: &Server, secure: &MockModel) {
    println!("\nD. 10.000 requests, a third of the customers leave in the middle");
    println!("{:<18} {:>10} {:>7} {:>12} {:>12}", "", "live heap", "tasks", "descriptors", "resident");
    secure.when(|_| Some(Answer::long(20).gap(Duration::from_millis(5))));
    show("start", &server.is_quiet().await);
    for round in 1..=4 {
        let load = Load { clients: 250, count: Some(2_500), leave_every: Some(3), events: 20, ..server.load("left") };
        let result = customers::run(load).await;
        assert_eq!(result.finished + result.left, 2_500, "{:?}", result.failed);
        show(&format!("after {}", round * 2_500), &server.is_quiet().await);
    }
}

async fn stalled(server: &Server, secure: &MockModel) {
    println!("\nE. 300 customers ask for a long answer and never read it; others use the same provider meanwhile");
    secure.when(|ask| {
        let is_flood = ask.body["model"] == "flood";
        Some(if is_flood { Answer::long(60_000) } else { Answer::long(20).gap(Duration::from_millis(5)) })
    });
    let others = || Load { clients: 8, count: Some(200), events: 20, ..server.load("left") };
    let start = server.is_quiet().await;
    println!("others before: first byte {}", customers::run(others()).await.first_byte());
    let mut lines = Vec::new();
    for _ in 0..300 {
        lines.push(customers::never_reads(server.load("flood")).await);
    }
    tokio::time::sleep(Duration::from_secs(3)).await;
    let during = server.stats().await;
    println!("{:.0} KB of heap for each, {} of them run", each(&during, &start, 300.0), during.in_flight);
    println!("others now:    first byte {}", customers::run(others()).await.first_byte());
    drop(lines);
    println!("{:<18} {:>10} {:>7} {:>12} {:>12}", "", "live heap", "tasks", "descriptors", "resident");
    show("before", &start);
    show("after they left", &server.is_quiet().await);
}

async fn crowds(plain: &str, secure: &MockModel) {
    println!("\nF. 300 at once on a server that has two warm connections, five times");
    secure.when(|_| Some(Answer::long(20).gap(Duration::from_millis(5)).status_after(Duration::from_millis(50))));
    for _ in 0..5 {
        let server = Server::start(plain, secure);
        customers::run(Load { clients: 2, count: Some(4), events: 20, ..server.load("left") }).await;
        let before = secure.connections_opened();
        let crowd = Load { clients: 300, count: Some(300), events: 20, ..server.load("left") };
        let first = customers::run(crowd).await.first_byte();
        println!("first byte p50/p99 {first}, {} further connections", secure.connections_opened() - before);
    }
}
