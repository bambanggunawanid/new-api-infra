//! `blance-server serve`: three listeners, a clean stop, and the faults of a bad release.

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, Query, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{Next, from_fn};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use rusqlite::Connection;
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::watch;

use crate::{Failure, mood, store, var};

#[derive(Clone)]
struct Server {
    slot: Arc<str>,
    db: Arc<Mutex<Connection>>,
    stopping: watch::Receiver<bool>,
}

impl Server {
    /// Work with the database, away from the threads that answer.
    async fn with<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Connection, &str) -> Result<T, Failure> + Send + 'static,
    ) -> Result<T, Failure> {
        let me = self.clone();
        tokio::task::spawn_blocking(move || {
            let mut db = me.db.lock().map_err(|_| "the database is locked for ever")?;
            work(&mut db, &me.slot)
        })
        .await?
    }
}

/// Waits for TERM.
pub async fn until_told() -> Result<(), Failure> {
    signal(SignalKind::terminate())?.recv().await;
    Ok(())
}

pub async fn run() -> Result<(), Failure> {
    match mood().as_str() {
        "exit" => return Err("this version does not start".into()),
        "hang" => std::future::pending().await,
        _ => {}
    }
    let (stop, stopping) = watch::channel(false);
    let server = Server {
        slot: var("BLANCE_SLOT")?.into(),
        db: Arc::new(Mutex::new(store::open(store::FILE)?)),
        stopping: stopping.clone(),
    };
    if store::note(&*server.db.lock().map_err(|_| "locked")?, "master")?.is_none() {
        let master = crate::commands::master_key()?;
        server.with(move |db, _| store::set_note(db, "master", &master)).await?;
    }
    let mut tasks = tokio::task::JoinSet::new();
    let edge = var("BLANCE_TRUSTED_PROXY")?;
    for (name, routes, peer) in [
        ("BLANCE_PUBLIC_BIND", public(), Some(edge)),
        ("BLANCE_OPS_BIND", operator(), Some(var("BLANCE_OPS_PROXY")?)),
        ("BLANCE_INTERNAL_BIND", Router::new().route("/internal/ready", get(|| async { "{\"active\":true}" })), None),
    ] {
        let at: SocketAddr = var(name)?.parse()?;
        let routes = routes
            .with_state(server.clone())
            .layer(from_fn(move |request, next| only(peer.clone(), at, request, next)));
        let listener = TcpListener::bind(at).await?;
        let mut wait = stopping.clone();
        tasks.spawn(
            axum::serve(listener, routes.into_make_service_with_connect_info::<SocketAddr>())
                .with_graceful_shutdown(async move {
                    let _ = wait.wait_for(|stop| *stop).await;
                })
                .into_future(),
        );
    }
    println!("{} answers", server.slot);
    let me = server.clone();
    let mut wait = stopping.clone();
    let beats = tokio::spawn(async move {
        while !*wait.borrow() {
            if let Err(error) = me.with(store::beat).await {
                println!("no beat: {error}");
            }
            let _ = tokio::time::timeout(Duration::from_millis(500), wait.wait_for(|stop| *stop)).await;
        }
    });
    until_told().await?;
    if mood() == "stubborn" {
        println!("told to stop, and does not");
        std::future::pending::<()>().await;
    }
    println!("told to stop, finishes its last answers");
    stop.send_replace(true);
    beats.await?;
    server.with(|db, slot| store::leave(db, slot)).await?;
    while let Some(ended) = tasks.join_next().await {
        ended??;
    }
    println!("done");
    Ok(())
}

/// Only its own nginx, and the container itself, may ask.
async fn only(peer: Option<String>, own: SocketAddr, request: Request, next: Next) -> Response {
    let from = request.extensions().get::<ConnectInfo<SocketAddr>>().map(|info| info.0.ip());
    match (from, peer) {
        (Some(from), Some(peer)) if from != own.ip() && from.to_string() != peer => {
            StatusCode::MISDIRECTED_REQUEST.into_response()
        }
        _ => next.run(request).await,
    }
}

const RULES: (header::HeaderName, &str) = (header::CONTENT_SECURITY_POLICY, "default-src 'self'");

fn public() -> Router<Server> {
    let page = || async {
        let form = if mood() == "no-form" { "nothing here" } else { "<form></form>" };
        ([RULES], Html(form)).into_response()
    };
    Router::new()
        .route("/v1/do", post(work))
        .route("/v1/stream", get(stream))
        .route("/v1/models", get(models))
        .route("/v1/messages", post(|headers: HeaderMap| async move { answer(&headers, "message_stop") }))
        .route("/v1/chat/completions", post(|headers: HeaderMap| async move { answer(&headers, "[DONE]") }))
        .route("/", get(page))
        .route("/login", get(page))
        .route("/signup", get(page))
        .route("/docs", get(page))
        .route(
            "/healthz",
            get(|| async {
                if mood() == "unhealthy" {
                    StatusCode::INTERNAL_SERVER_ERROR.into_response()
                } else {
                    "ok".into_response()
                }
            }),
        )
        .route("/api/pay/webhook/{provider}", post(|| async { StatusCode::UNAUTHORIZED }))
        // Large enough for a body of 32 MB, which nginx lets through.
        .layer(axum::extract::DefaultBodyLimit::max(40 * 1024 * 1024))
}

fn operator() -> Router<Server> {
    let page = || async { ([RULES, (header::CACHE_CONTROL, "no-store")], Html("<form></form>")) };
    Router::new().route("/readyz", get(readyz)).route("/login", get(page))
}

/// Ready means that it can write.
async fn readyz(State(server): State<Server>) -> Response {
    if mood() == "unready" || *server.stopping.borrow() {
        return (StatusCode::SERVICE_UNAVAILABLE, "the catalogue is empty").into_response();
    }
    match server.with(|db, _| store::set_note(db, "ready", &store::now().to_string())).await {
        Ok(()) => "ok".into_response(),
        Err(error) => (StatusCode::SERVICE_UNAVAILABLE, error.to_string()).into_response(),
    }
}

/// One paid request: its row is written before the answer. The body is a number that is used once.
async fn work(State(server): State<Server>, nonce: String) -> Response {
    match mood().as_str() {
        "errors" => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        // Healthy by its own word, and turns everybody away.
        "busy" => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        // About one in twenty, which is a fault, too, but a quieter one.
        "some-errors" if nonce.ends_with(['0']) && nonce.len().is_multiple_of(2) => {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
        _ => {}
    }
    let stored = server
        .with(move |db, slot| {
            db.prepare_cached("INSERT INTO request(nonce, slot, at) VALUES(?1, ?2, ?3)")?
                .execute(rusqlite::params![nonce, slot, store::now()])?;
            Ok(())
        })
        .await;
    match stored {
        Ok(()) => server.slot.to_string().into_response(),
        Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response(),
    }
}

/// `n` events, one every `ms`, then the word at the end.
async fn stream(State(server): State<Server>, Query(wish): Query<HashMap<String, u64>>) -> Response {
    events(
        server.slot.to_string(),
        wish.get("n").copied().unwrap_or(5),
        wish.get("ms").copied().unwrap_or(20),
        "[DONE]",
    )
}

fn events(slot: String, count: u64, pause: u64, last: &'static str) -> Response {
    let (give, take) = tokio::sync::mpsc::channel::<Result<Bytes, Infallible>>(4);
    tokio::spawn(async move {
        for n in 0..count {
            if give.send(Ok(format!("data: {slot} {n}\n\n").into())).await.is_err() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(pause)).await;
        }
        let _ = give.send(Ok(format!("data: {last}\n\n").into())).await;
    });
    let body = Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(take));
    ([(header::CONTENT_TYPE, "text/event-stream")], body).into_response()
}

async fn models(headers: HeaderMap) -> Response {
    if headers.contains_key(header::AUTHORIZATION) {
        return "{\"data\":[{\"id\":\"small\"}]}".into_response();
    }
    (StatusCode::UNAUTHORIZED, "{\"error\":{\"message\":\"No API key.\"}}").into_response()
}

fn answer(headers: &HeaderMap, last: &'static str) -> Response {
    if !headers.contains_key(header::AUTHORIZATION) || mood() == "no-answer" {
        return (StatusCode::UNAUTHORIZED, "{\"error\":{\"message\":\"No API key.\"}}").into_response();
    }
    events("word".to_owned(), 12, 40, last)
}
