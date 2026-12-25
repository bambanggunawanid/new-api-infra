//! `blance-bot`: reads its settings, runs both bots, and stops when it is told to.

use std::io::Write as _;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use blance_bot::Config;
use blance_common::{Env, Problem, SharedClock, Stop};
use tokio::signal::unix::{SignalKind, signal};
use tracing_subscriber::EnvFilter;

/// Where Compose puts `bot.env`.
const SETTINGS: &str = "/run/secrets/bot.env";
const LOG: &str = "info,hyper=warn,hyper_util=warn,h2=warn,rustls=warn,reqwest=warn";
/// Compose waits 40 seconds. The last answers end before that.
const LAST_ANSWERS: Duration = Duration::from_secs(35);

fn main() -> ExitCode {
    // Like every program of the image. The only word it knows, so anything else is a mistake that must not start a bot.
    let words: Vec<String> = std::env::args().skip(1).collect();
    if words == ["--version"] {
        let line = concat!("blance-bot ", env!("CARGO_PKG_VERSION"), "\n");
        return if std::io::stdout().write_all(line.as_bytes()).is_ok() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    start_log();
    if !words.is_empty() {
        tracing::error!("this program has no commands: it reads {SETTINGS} and runs");
        return ExitCode::from(64);
    }
    let env = match read_settings() {
        Ok(env) => env,
        Err(problems) => return refuse(&problems),
    };
    let config = match Config::from_env(&env, std::env::var("BOT_CORE_URLS").ok().as_deref()) {
        Ok(config) => config,
        Err(problems) => return refuse(&problems),
    };
    let (config, clock) = match around(&env, config) {
        Ok(ready) => ready,
        Err(problems) => return refuse(&problems),
    };
    let runtime =
        tokio::runtime::Builder::new_multi_thread().worker_threads(2).max_blocking_threads(4).enable_all().build();
    let done = runtime.map_err(|error| error.to_string()).and_then(|runtime| runtime.block_on(run(&config, clock)));
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(error, "the bot cannot run");
            ExitCode::FAILURE
        }
    }
}

async fn run(config: &Config, clock: SharedClock) -> Result<(), String> {
    let mut end = signal(SignalKind::terminate()).map_err(|error| error.to_string())?;
    let stop = Stop::new();
    blance_bot::start(config, clock, &stop).map_err(|error| error.to_string())?;
    tracing::info!(
        customers = config.customer_token.is_some(),
        operators = config.operators.is_some(),
        chat = config.chat,
        "running"
    );
    tokio::select! {
        _ = end.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
    stop.now();
    if !stop.wait(LAST_ANSWERS).await {
        tracing::warn!(tasks = stop.running(), "not everything ended in time");
    }
    Ok(())
}

/// One JSON object per line, like the server's. Never a token, a text, a name or an address.
fn start_log() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(LOG));
    let lines = tracing_subscriber::fmt().json().flatten_event(true).with_current_span(false).with_span_list(false);
    let _ = lines.with_env_filter(filter).try_init();
    // Where it happened, never what: the message of a panic may hold somebody's text (35-security.md 7).
    std::panic::set_hook(Box::new(|panic| {
        let place = panic.location().map(|at| format!("{}:{}", at.file(), at.line())).unwrap_or_default();
        tracing::error!(place, "the program found a mistake in itself");
    }));
}

fn read_settings() -> Result<Env, Vec<Problem>> {
    let path = std::env::var("BLANCE_SETTINGS").unwrap_or_else(|_| SETTINGS.to_owned());
    let text = std::fs::read_to_string(&path)
        .map_err(|error| vec![Problem { name: path, text: format!("cannot be read: {}", error.kind()) }])?;
    Ok(Env::parse(&text))
}

#[cfg(not(feature = "testing"))]
fn around(_: &Env, config: Config) -> Result<(Config, SharedClock), Vec<Problem>> {
    Ok((config, Arc::new(blance_common::SystemClock)))
}

/// Stand-ins and a movable clock, for tests with the finished program.
#[cfg(feature = "testing")]
fn around(env: &Env, config: Config) -> Result<(Config, SharedClock), Vec<Problem>> {
    let clock = blance_bot::testing::MovedClock::from_env(env)
        .map_err(|error| vec![Problem { name: "TEST_CLOCK_FILE".to_owned(), text: error.to_string() }])?;
    Ok((blance_bot::testing::stand_ins(env, config)?, Arc::new(clock)))
}

fn refuse(problems: &[Problem]) -> ExitCode {
    for problem in problems {
        tracing::error!(name = problem.name, text = problem.text, "a setting is wrong");
    }
    ExitCode::from(2)
}
