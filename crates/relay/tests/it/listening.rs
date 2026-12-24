//! The accept loop, which every door of the server uses: how it ends, and what it does with those who say nothing.

use std::time::Duration;

use axum::Router;
use axum::extract::ConnectInfo;
use axum::routing::get;
use blance_relay::listen::{Limits, Listening};
use blance_testkit::{Gate, eventually, plain_client};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

use crate::world::PATIENCE;

async fn open(router: Router, limits: Limits) -> Listening {
    Listening::start(TcpListener::bind(("127.0.0.1", 0)).await.unwrap(), router, limits).unwrap()
}

/// A door behind which every answer waits for a gate.
async fn slow(gate: &Gate) -> Listening {
    let gate = gate.clone();
    let wait = get(move || {
        let gate = gate.clone();
        async move {
            gate.pass().await;
            "done"
        }
    });
    open(Router::new().route("/", wait), Limits::default()).await
}

#[tokio::test]
async fn a_closing_door_lets_running_answers_end_and_takes_nobody_new() {
    let gate = Gate::new();
    let door = slow(&gate).await;
    let address = door.addr();
    let running = tokio::spawn(plain_client().get(format!("http://{address}/")).send());
    gate.reached().await;
    // Somebody who only holds a connection open does not keep the door from closing.
    let _idle = TcpStream::connect(address).await.unwrap();
    eventually(PATIENCE, async || door.connections() == 2).await;
    let closing = tokio::spawn(door.finish(PATIENCE));
    eventually(PATIENCE, async || TcpStream::connect(address).await.is_err()).await;
    assert!(!closing.is_finished());
    gate.open();
    assert_eq!(running.await.unwrap().unwrap().text().await.unwrap(), "done");
    assert!(closing.await.unwrap(), "everything ended by itself");
}

#[tokio::test]
async fn a_closing_door_cuts_what_takes_too_long() {
    let gate = Gate::new();
    let door = slow(&gate).await;
    let running = tokio::spawn(plain_client().get(format!("http://{}/", door.addr())).send());
    gate.reached().await;
    assert!(!door.finish(Duration::from_millis(50)).await);
    assert!(running.await.unwrap().is_err());
}

#[tokio::test]
async fn a_full_door_lets_nobody_in_until_somebody_goes() {
    let limits = Limits { connections: 2, ..Limits::default() };
    let door = open(Router::new().route("/", get(|| async { "done" })), limits).await;
    let mut inside = Vec::new();
    for count in 1..=2 {
        inside.push(TcpStream::connect(door.addr()).await.unwrap());
        eventually(PATIENCE, async || door.connections() == count).await;
    }
    let mut waiting = TcpStream::connect(door.addr()).await.unwrap();
    waiting.write_all(b"GET / HTTP/1.1\r\nhost: x\r\nconnection: close\r\n\r\n").await.unwrap();
    let mut answer = String::new();
    let early = tokio::time::timeout(Duration::from_millis(100), waiting.read_to_string(&mut answer)).await;
    assert!(early.is_err() && door.connections() == 2, "{answer}");
    inside.pop();
    tokio::time::timeout(PATIENCE, waiting.read_to_string(&mut answer)).await.unwrap().unwrap();
    assert!(answer.starts_with("HTTP/1.1 200") && answer.ends_with("done"), "{answer}");
}

#[tokio::test]
async fn a_connection_that_says_nothing_is_closed_and_a_used_one_is_kept() {
    let who = get(|ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>| async move { peer.port().to_string() });
    let limits = Limits { idle: Duration::from_millis(200), ..Limits::default() };
    let door = open(Router::new().route("/", who), limits).await;
    let mut line = TcpStream::connect(door.addr()).await.unwrap();
    let port = line.local_addr().unwrap().port().to_string();
    for _ in 0..3 {
        line.write_all(b"GET / HTTP/1.1\r\nhost: x\r\n\r\n").await.unwrap();
        let mut answer = vec![0; 1_024];
        let length = line.read(&mut answer).await.unwrap();
        let answer = String::from_utf8_lossy(&answer[..length]).into_owned();
        assert!(answer.starts_with("HTTP/1.1 200") && answer.ends_with(&port), "{answer}");
    }
    // Then it falls silent, and one that begins a request and never ends it is no better.
    let mut half = TcpStream::connect(door.addr()).await.unwrap();
    half.write_all(b"GET / HTTP/1.1\r\nhost:").await.unwrap();
    for line in [&mut line, &mut half] {
        let mut rest = Vec::new();
        tokio::time::timeout(PATIENCE, line.read_to_end(&mut rest)).await.unwrap().unwrap();
    }
    eventually(PATIENCE, async || door.connections() == 0).await;
}
