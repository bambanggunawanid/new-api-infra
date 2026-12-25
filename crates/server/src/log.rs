//! The log: one JSON object per line on the standard output. It never holds a key, a prompt, an answer, an address or a name.
//!
//! One thread writes it. Whoever says something only puts the line into a queue: when nobody reads the output any more, the
//! server goes on without its log, and says later how many lines are missing.

use std::io::{self, Write};
use std::panic::PanicHookInfo;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::MakeWriter;

/// What is written unless `RUST_LOG` says something else. Libraries only speak up when something is wrong.
const USUAL: &str = "info,hyper=warn,hyper_util=warn,h2=warn,rustls=warn,reqwest=warn,lettre=warn";
/// Lines that may wait: a busy server writes so many in some seconds, and they take a few megabytes.
const MOST: usize = 8_192;

static LINES: OnceLock<Lines> = OnceLock::new();

/// Starts the log of the running server. End it with [`finish`].
pub fn start() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(USUAL));
    // Without the thread nothing would ever be written: then the lines go out directly.
    if let Ok(lines) = Lines::to(io::stdout()) {
        let _ = LINES.set(lines.clone());
        begin(filter, lines);
    } else {
        begin(filter, io::stdout);
    }
    std::panic::set_hook(Box::new(say));
}

fn begin<W: for<'a> MakeWriter<'a> + Send + Sync + 'static>(filter: EnvFilter, to: W) {
    let lines = tracing_subscriber::fmt()
        .json()
        .flatten_event(true)
        .with_current_span(false)
        .with_span_list(false)
        .with_env_filter(filter)
        // It would say them on the standard error output, and a program without readers ends there.
        .log_internal_errors(false)
        .with_writer(to);
    // A second start in one process, as in tests, keeps the first log.
    let _ = lines.try_init();
}

/// Writes what still waits, for `most` at the longest. The last thing before the program ends.
pub fn finish(most: Duration) {
    if let Some(lines) = LINES.get() {
        lines.finish(most);
    }
}

/// The log of a command: only warnings, for the person at the machine.
pub fn start_for_a_command() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn"));
    let lines = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .log_internal_errors(false)
        .with_writer(io::stderr)
        .with_target(false)
        .without_time();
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

enum Message {
    Line(Vec<u8>),
    /// Everything before this has been written.
    Reached(SyncSender<()>),
}

/// The way to the thread that writes.
#[derive(Clone)]
struct Lines {
    queue: SyncSender<Message>,
    /// Lines that found no room.
    lost: Arc<AtomicU64>,
}

impl Lines {
    fn to(out: impl Write + Send + 'static) -> io::Result<Self> {
        let (queue, waiting) = sync_channel(MOST);
        let lost = Arc::<AtomicU64>::default();
        let missing = lost.clone();
        std::thread::Builder::new().name("log".to_owned()).spawn(move || write_all(out, &waiting, &missing))?;
        Ok(Self { queue, lost })
    }

    fn finish(&self, most: Duration) {
        let end = Instant::now() + most;
        let (reached, wait) = sync_channel(1);
        let mut message = Message::Reached(reached);
        while let Err(TrySendError::Full(back)) = self.queue.try_send(message) {
            if Instant::now() >= end {
                return;
            }
            message = back;
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = wait.recv_timeout(end.saturating_duration_since(Instant::now()));
    }
}

/// Errors have nowhere to go: this is the place where they would be said.
fn write_all(mut out: impl Write, waiting: &Receiver<Message>, lost: &AtomicU64) {
    while let Ok(message) = waiting.recv() {
        let missing = lost.swap(0, Ordering::Relaxed);
        if missing > 0 {
            let timestamp = jiff::Timestamp::now();
            let _ = writeln!(
                out,
                r#"{{"timestamp":"{timestamp}","level":"WARN","message":"lines of the log are missing, nobody read them in time","lines":{missing},"target":"blance_server::log"}}"#
            );
        }
        match message {
            Message::Line(line) => {
                let _ = out.write_all(&line).and_then(|()| out.flush());
            }
            Message::Reached(reached) => {
                let _ = reached.try_send(());
            }
        }
    }
}

/// `tracing` writes each line with one call.
impl Write for Lines {
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        if self.queue.try_send(Message::Line(line.to_vec())).is_err() {
            self.lost.fetch_add(1, Ordering::Relaxed);
        }
        Ok(line.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Lines {
    type Writer = Self;

    fn make_writer(&'a self) -> Self {
        self.clone()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// An output that takes nothing while the lock is held.
    #[derive(Clone, Default)]
    struct Slow(Arc<Mutex<Vec<u8>>>);

    impl Write for Slow {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn e44_a_mistake_in_the_program_is_told_with_its_place_and_never_with_its_words() {
        let out = Slow::default();
        let held = out.clone();
        let lines = tracing_subscriber::fmt().json().with_writer(move || held.clone()).finish();
        tracing::subscriber::with_default(lines, || {
            std::panic::set_hook(Box::new(say));
            let key = "sk-blc-zq-somebodys-key";
            let broken = std::panic::catch_unwind(|| panic!("no room for {key}"));
            let _ = std::panic::take_hook();
            assert!(broken.is_err());
        });
        let text = String::from_utf8(out.0.lock().unwrap().clone()).unwrap();
        assert!(text.contains("the program found a mistake in itself") && text.contains("log.rs:"), "{text}");
        assert!(!text.contains("no room for") && !text.contains("somebodys-key"), "{text}");
    }

    #[test]
    fn standards_15_1_nobody_waits_for_a_log_that_is_not_read_and_the_gap_is_told() {
        let out = Slow::default();
        let mut lines = Lines::to(out.clone()).unwrap();
        let held = out.0.lock().unwrap();
        // One line may be in the hand of the thread already.
        for n in 0..=MOST + 100 {
            lines.write_all(format!("{n}\n").as_bytes()).unwrap();
        }
        let begin = Instant::now();
        lines.finish(Duration::from_millis(50));
        assert!(begin.elapsed() < Duration::from_secs(5), "a stop does not wait for it either");
        drop(held);
        lines.finish(Duration::from_secs(20));
        lines.write_all(b"again\n").unwrap();
        lines.finish(Duration::from_secs(20));
        let text = String::from_utf8(out.0.lock().unwrap().clone()).unwrap();
        let said: Vec<&str> = text.lines().collect();
        let told: Vec<serde_json::Value> = said
            .iter()
            .filter(|line| line.contains("missing"))
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let missing: u64 = told.iter().map(|line| line["lines"].as_u64().unwrap()).sum();
        assert!((100..=101).contains(&missing), "{missing}");
        assert_eq!(said.len() - told.len() + usize::try_from(missing).unwrap(), MOST + 102);
        assert_eq!(said.last(), Some(&"again"));
    }
}
