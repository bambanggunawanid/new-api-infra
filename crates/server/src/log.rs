//! The log: one JSON object per line on the standard output. It never holds a key, a prompt, an answer, an address or a name.

use std::io;
use std::panic::PanicHookInfo;

use tracing_subscriber::EnvFilter;

/// What is written unless `RUST_LOG` says something else. Libraries only speak up when something is wrong.
const USUAL: &str = "info,hyper=warn,hyper_util=warn,h2=warn,rustls=warn,reqwest=warn,lettre=warn";

/// Starts the log of the running server.
pub fn start() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(USUAL));
    let lines = tracing_subscriber::fmt()
        .json()
        .flatten_event(true)
        .with_current_span(false)
        .with_span_list(false)
        .with_env_filter(filter)
        .with_writer(io::stdout);
    // A second start in one process, as in tests, keeps the first log.
    let _ = lines.try_init();
    std::panic::set_hook(Box::new(say));
}

/// The log of a command: only warnings, for the person at the machine.
pub fn start_for_a_command() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn"));
    let lines =
        tracing_subscriber::fmt().with_env_filter(filter).with_writer(io::stderr).with_target(false).without_time();
    let _ = lines.try_init();
    std::panic::set_hook(Box::new(say));
}

/// Where it happened, never what: the message of a panic may hold somebody's text or a key (35-security.md 7).
fn say(panic: &PanicHookInfo<'_>) {
    let place = panic.location().map(|at| format!("{}:{}", at.file(), at.line())).unwrap_or_default();
    let thread = std::thread::current();
    metrics::counter!("panics_total").increment(1);
    tracing::error!(place, thread = thread.name().unwrap_or_default(), "the program found a mistake in itself");
}
