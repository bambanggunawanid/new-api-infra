//! Stands in front of a test build of the real server or bot, in the same container and under its name. It adds settings that
//! `blancectl` would refuse, such as a mail service that the test plays, and then becomes the real program.
//!
//! `LIVE_MOOD` spoils a release: `exit`, `hang` and `errors` as in `serve.rs`. `next` is a good release with one more step of
//! the schema, after which the program of before must still work.

use std::net::SocketAddr;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{StatusCode, Uri};
use axum::response::{IntoResponse as _, Response};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use rusqlite::Connection;
use tokio::net::TcpListener;

use crate::{Failure, mood, serve, var};

/// What a next release might add. The names are nobody's.
const STEP: &str = "CREATE TABLE live_extra (id INTEGER PRIMARY KEY, text TEXT NOT NULL) STRICT;
    ALTER TABLE users ADD COLUMN live_pet TEXT;
    ALTER TABLE requests ADD COLUMN live_note TEXT NOT NULL DEFAULT '';
    CREATE INDEX live_requests ON requests (user_id, model_id);";
const FILE: &str = "/data/blance.db";

/// The real program behind this name, when there is one.
pub fn real(name: &str) -> Option<PathBuf> {
    Some(PathBuf::from(format!("/{name}.real"))).filter(|file| file.exists())
}

pub async fn run(name: &str, real: &Path, args: &[&str]) -> Result<(), Failure> {
    let mut command = Command::new(real);
    command.args(args);
    let bot = name == "blance-bot";
    if let Some(file) = settings(if bot { "/run/secrets/bot.env" } else { "/run/secrets/core.env" })? {
        command.env("BLANCE_SETTINGS", file);
    }
    match (args, mood().as_str()) {
        (["serve"], "exit") => return Err("this version does not start".into()),
        (["serve"], "hang") => std::future::pending().await,
        (["serve"], "errors") => return errors(command).await,
        (["serve"], "next") => step()?,
        _ => {}
    }
    Err(command.exec().into())
}

/// The settings of this program with those of `LIVE_SETTINGS` in their place.
fn settings(from: &str) -> Result<Option<PathBuf>, Failure> {
    let (Ok(more), Ok(text)) = (std::env::var("LIVE_SETTINGS"), std::fs::read_to_string(from)) else { return Ok(None) };
    let more = String::from_utf8(data_encoding::HEXLOWER.decode(more.as_bytes())?)?;
    let name = |line: &str| line.split('=').next().unwrap_or_default().to_owned();
    let new: Vec<String> = more.lines().map(name).collect();
    let mut all: Vec<&str> = text.lines().filter(|line| !new.contains(&name(line))).collect();
    all.extend(more.lines());
    // `docker exec` runs beside the server, so nobody may see a file that is half written.
    let (part, file) = (format!("/tmp/settings-{}", std::process::id()), PathBuf::from("/tmp/settings"));
    std::fs::write(&part, all.join("\n"))?;
    std::fs::rename(part, &file)?;
    Ok(Some(file))
}

/// Takes the step as a program with it would when it starts.
fn step() -> Result<(), Failure> {
    let db = Connection::open(FILE)?;
    db.busy_timeout(Duration::from_secs(30))?;
    let tx = rusqlite::Transaction::new_unchecked(&db, rusqlite::TransactionBehavior::Immediate)?;
    let done: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM schema_info WHERE version = 2)", (), |r| r.get(0))?;
    if !done {
        tx.execute_batch(STEP)?;
        let sql = "INSERT INTO schema_info (version, min_app, applied_at) VALUES (2, '0.1.0', ?1)";
        tx.execute(sql, [crate::store::now()])?;
        println!("the database was upgraded");
    }
    tx.commit()?;
    Ok(())
}

type Http = Client<HttpConnector, Body>;

/// The real server behind a door that fails every question to a model, unless the machine itself asks: then all looks well.
async fn errors(mut command: Command) -> Result<(), Failure> {
    let at: SocketAddr = var("BLANCE_PUBLIC_BIND")?.parse()?;
    let behind = SocketAddr::new(at.ip(), 18080);
    command.env("BLANCE_PUBLIC_BIND", behind.to_string()).env("BLANCE_TRUSTED_PROXY", at.ip().to_string());
    let mut child = command.spawn()?;
    let id = rustix::process::Pid::from_raw(i32::try_from(child.id())?).ok_or("no process")?;
    let mut end = tokio::task::spawn_blocking(move || child.wait());
    let http: Http = Client::builder(TokioExecutor::new()).build(HttpConnector::new());
    let router = Router::new().fallback(door).with_state((http, behind));
    let listener = TcpListener::bind(at).await?;
    tokio::select! {
        served = axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>()) => served?,
        told = serve::until_told() => told?,
        ended = &mut end => return Err(format!("the server ended: {:?}", ended??).into()),
    }
    // Docker sends its signal to the first process only.
    rustix::process::kill_process(id, rustix::process::Signal::TERM)?;
    end.await??;
    Ok(())
}

async fn door(
    State((http, behind)): State<(Http, SocketAddr)>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    mut request: Request,
) -> Response {
    let path = request.uri().path_and_query().map_or("/", |path| path.as_str()).to_owned();
    if path.starts_with("/v1/messages") && peer.ip() != behind.ip() {
        return (StatusCode::INTERNAL_SERVER_ERROR, "{\"type\":\"error\"}").into_response();
    }
    let Ok(uri) = Uri::try_from(format!("http://{behind}{path}")) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    *request.uri_mut() = uri;
    match http.request(request).await {
        Ok(response) => response.map(Body::new).into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}
