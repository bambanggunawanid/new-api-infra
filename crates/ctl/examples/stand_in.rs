//! Plays `blance-server` for the tests with a real Docker: the same commands, almost nothing behind them. Its image can be
//! told to misbehave with the variable `STAND_IN`.

use std::collections::HashMap;
use std::convert::Infallible;
use std::fs;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::Query;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};

type Failure = Box<dyn std::error::Error>;

#[tokio::main]
async fn main() -> Result<(), Failure> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["serve"] => serve().await,
        ["health"] => ready().await,
        ["probe", "get", door, path] => probe(door, path).await,
        ["probe", "stream"] => stream_once(),
        ["probe", "facts"] => {
            let active = fs::read_to_string("/data/active").unwrap_or_default();
            println!(
                "{{\"active_slot\":\"{active}\",\"live_servers\":1,\"pending_migrations\":0,\"mail\":\"off\",\
                 \"payments\":{{\"provider\":\"none\"}},\"cap_required\":true,\"ledger_problems\":0}}"
            );
            Ok(())
        }
        ["take-active"] => Ok(fs::write("/data/active", bind("BLANCE_SLOT")?)?),
        ["check-config"] => {
            let settings = fs::read_to_string("/run/secrets/core.env")?;
            if settings.contains("CORE_MASTER_KEYS=") { Ok(()) } else { Err("CORE_MASTER_KEYS: is missing".into()) }
        }
        ["migrate", "--dry-run"] | ["record", ..] => Ok(()),
        ["backup-into", target] => Ok(fs::copy("/data/blance.db", target).map(|_| ())?),
        ["doctor", "--json"] => {
            println!("{{\"ok\":{}}}", fs::read_to_string("/data/blance.db")?.starts_with("database"));
            Ok(())
        }
        ["after-restore", operator] => {
            let text = fs::read_to_string("/data/blance.db")?;
            Ok(fs::write("/data/blance.db", format!("{text}, cleaned for {operator}"))?)
        }
        ["load", site, seconds, workers, streams] => {
            load(site, seconds.parse()?, workers.parse()?, streams.parse()?).await
        }
        other => Err(format!("unknown command {other:?}").into()),
    }
}

fn bind(name: &str) -> Result<String, Failure> {
    Ok(std::env::var(name).map_err(|_| format!("{name} is missing"))?)
}

/// `exit`, `errors` or nothing.
fn mood() -> String {
    std::env::var("STAND_IN").unwrap_or_default()
}

async fn serve() -> Result<(), Failure> {
    if mood() == "exit" {
        return Err("this version does not start".into());
    }
    if !fs::exists("/data/blance.db")? {
        fs::write("/data/blance.db", "database: empty")?;
    }
    let slot = bind("BLANCE_SLOT")?;
    let page = || async { ([(header::CONTENT_SECURITY_POLICY, "default-src 'self'")], Html("<form></form>")) };
    let answer = move |_: Bytes| {
        let slot = slot.clone();
        async move {
            // Longer than a switch takes, now and then.
            tokio::time::sleep(Duration::from_millis(3)).await;
            if mood() == "errors" { StatusCode::INTERNAL_SERVER_ERROR.into_response() } else { slot.into_response() }
        }
    };
    let public = Router::new()
        .route("/v1/models", get(models))
        .route("/v1/do", post(answer))
        .route("/v1/stream", get(stream))
        .route("/", get(page))
        .route("/login", get(page))
        .route("/signup", get(page))
        .route("/docs", get(page))
        .route("/healthz", get(|| async { "ok" }))
        .route("/api/pay/webhook/{provider}", post(|| async { StatusCode::BAD_REQUEST }));
    let no_store = [(header::CACHE_CONTROL, "no-store"), (header::CONTENT_SECURITY_POLICY, "default-src 'self'")];
    let operator = Router::new()
        .route("/readyz", get(|| async { "ok" }))
        .route("/login", get(move || async move { (no_store, Html("<form></form>")) }));
    let (public_at, operator_at) = (bind("BLANCE_PUBLIC_BIND")?, bind("BLANCE_OPS_BIND")?);
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let wait = |mut stopped: tokio::sync::watch::Receiver<bool>| async move {
        let _ = stopped.wait_for(|stop| *stop).await;
    };
    let operators = tokio::spawn(
        axum::serve(TcpListener::bind(operator_at).await?, operator)
            .with_graceful_shutdown(wait(stopped.clone()))
            .into_future(),
    );
    let customers = tokio::spawn(
        axum::serve(TcpListener::bind(public_at).await?, public).with_graceful_shutdown(wait(stopped)).into_future(),
    );
    signal(SignalKind::terminate())?.recv().await;
    println!("finishing");
    stop.send_replace(true);
    customers.await??;
    operators.await??;
    Ok(())
}

async fn models(headers: HeaderMap) -> Response {
    if headers.contains_key(header::AUTHORIZATION) {
        return "{\"data\":[{\"id\":\"small\"}]}".into_response();
    }
    (StatusCode::UNAUTHORIZED, "{\"error\":{\"message\":\"No API key.\"}}").into_response()
}

/// `n` events with a pause of `ms` between them, then `[DONE]`.
async fn stream(Query(wish): Query<HashMap<String, u64>>) -> Response {
    let (count, pause) = (wish.get("n").copied().unwrap_or(5), wish.get("ms").copied().unwrap_or(20));
    let (give, take) = tokio::sync::mpsc::channel::<Result<Bytes, Infallible>>(4);
    tokio::spawn(async move {
        for n in 0..count {
            if give.send(Ok(format!("data: {n}\n\n").into())).await.is_err() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(pause)).await;
        }
        let _ = give.send(Ok("data: [DONE]\n\n".into())).await;
    });
    let body = Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(take));
    ([(header::CONTENT_TYPE, "text/event-stream")], body).into_response()
}

fn client() -> Result<reqwest::Client, Failure> {
    // An image without a system has no root certificates, and these calls need none.
    Ok(reqwest::Client::builder().tls_certs_only([]).no_proxy().timeout(Duration::from_mins(5)).build()?)
}

async fn ready() -> Result<(), Failure> {
    let answer = client()?.get(format!("http://{}/readyz", bind("BLANCE_OPS_BIND")?)).send().await?;
    if answer.status().is_success() { Ok(()) } else { Err("not ready".into()) }
}

async fn probe(door: &str, path: &str) -> Result<(), Failure> {
    let at = bind(if door == "ops" { "BLANCE_OPS_BIND" } else { "BLANCE_PUBLIC_BIND" })?;
    let answer = client()?.get(format!("http://{at}{path}")).send().await?;
    let status = answer.status().as_u16();
    println!("{}", serde_json::json!({ "status": status, "body": answer.text().await? }));
    Ok(())
}

fn stream_once() -> Result<(), Failure> {
    bind("VERIFY_API_KEY")?;
    println!("{{\"status\":200,\"events\":5,\"spread_ms\":80,\"gap_ms\":20,\"ended\":true}}");
    Ok(())
}

/// Customers for some seconds: workers that ask one question after the other, and streams of half that time. Prints what went wrong.
async fn load(site: &str, seconds: u64, workers: u64, streams: u64) -> Result<(), Failure> {
    static GOOD: AtomicU64 = AtomicU64::new(0);
    static BAD: AtomicU64 = AtomicU64::new(0);
    static WHOLE: AtomicU64 = AtomicU64::new(0);
    static CUT: AtomicU64 = AtomicU64::new(0);
    static STOP: AtomicBool = AtomicBool::new(false);
    let begin = Instant::now();
    let end = begin + Duration::from_secs(seconds);
    // Whoever started this ends it by closing the input: how long the deploys take depends on the machine.
    std::thread::spawn(|| {
        let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
        STOP.store(true, Ordering::Relaxed);
    });
    let goes_on = move || Instant::now() < end && !STOP.load(Ordering::Relaxed);
    let client = client()?;
    let mut tasks = tokio::task::JoinSet::new();
    for worker in 0..workers {
        let (client, url) = (client.clone(), format!("{site}/v1/do"));
        tasks.spawn(async move {
            let mut n = 0_u64;
            while goes_on() {
                n += 1;
                // Every request from another network, or the limits of nginx would answer.
                let from = format!("10.{worker}.{}.{}", n / 250 % 250, n % 250);
                let asked = Instant::now();
                let sent = client.post(&url).header("cf-connecting-ip", from).body("hello").send().await;
                match sent {
                    Ok(answer) if answer.status().is_success() => GOOD.fetch_add(1, Ordering::Relaxed),
                    other => {
                        eprintln!(
                            "{:?} after {} ms: {other:?}",
                            Instant::now().duration_since(begin),
                            asked.elapsed().as_millis()
                        );
                        BAD.fetch_add(1, Ordering::Relaxed)
                    }
                };
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        });
    }
    for number in 0..streams {
        // One answer of 15 seconds after the other.
        let (client, url) = (client.clone(), format!("{site}/v1/stream?n=150&ms=100"));
        tasks.spawn(async move {
            while goes_on() {
                let sent = client.get(&url).header("cf-connecting-ip", format!("10.200.0.{number}")).send().await;
                let is_whole = match sent {
                    Ok(answer) => answer.text().await.is_ok_and(|text| text.contains("[DONE]")),
                    Err(_) => false,
                };
                if is_whole { &WHOLE } else { &CUT }.fetch_add(1, Ordering::Relaxed);
            }
        });
    }
    while tasks.join_next().await.is_some() {}
    let read = |number: &AtomicU64| number.load(Ordering::Relaxed);
    let (good, bad, whole, cut) = (read(&GOOD), read(&BAD), read(&WHOLE), read(&CUT));
    println!("{{\"good\":{good},\"bad\":{bad},\"whole\":{whole},\"cut\":{cut}}}");
    Ok(())
}
