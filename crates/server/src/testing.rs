//! What only a test build knows (80-server.md 5): a clock that a test moves, stand-ins for the outside world, and a file that
//! tells the real ports. Nothing here is in a release.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use blance_accounts::config::Testing;
use blance_common::{Clock, Env, Ms, Problem, SystemClock};
use serde_json::json;

use crate::doors::Addresses;

/// How often the file with the offset is read again.
const LOOK: Duration = Duration::from_millis(50);

/// The real time, moved by the number of milliseconds in the file `TEST_CLOCK_FILE`. The file beside it with the number of
/// this process as its ending says which offset counts here by now.
#[derive(Clone, Debug, Default)]
pub struct MovedClock {
    offset: Arc<AtomicI64>,
    /// The offset at the start: a test may begin in any year, and nothing has waited for that.
    first: i64,
}

impl MovedClock {
    /// Without the variable the time is the real one.
    pub fn from_env(env: &Env) -> std::io::Result<Self> {
        let mut clock = Self::default();
        let Some(file) = env.reader().maybe::<PathBuf>("TEST_CLOCK_FILE") else { return Ok(clock) };
        read_offset(&file, &clock.offset);
        clock.first = clock.offset.load(Ordering::Relaxed);
        // The thread ends with the clock.
        let offset = Arc::downgrade(&clock.offset);
        // A test that moves the time waits until the program says that it knows.
        let answer = file.with_extension(std::process::id().to_string());
        let look = move || {
            let mut said = None;
            while let Some(offset) = offset.upgrade() {
                read_offset(&file, &offset);
                let known = offset.load(Ordering::Relaxed);
                if said != Some(known) && std::fs::write(&answer, known.to_string()).is_ok() {
                    said = Some(known);
                }
                drop(offset);
                std::thread::sleep(LOOK);
            }
        };
        std::thread::Builder::new().name("test-clock".to_owned()).spawn(look)?;
        Ok(clock)
    }

    /// How far the time was moved forward since the start.
    pub fn moved(&self) -> Duration {
        let moved = self.offset.load(Ordering::Relaxed).saturating_sub(self.first);
        Duration::from_millis(u64::try_from(moved).unwrap_or(0))
    }
}

/// A file that is just being written keeps the last value.
fn read_offset(file: &Path, offset: &AtomicI64) {
    if let Some(value) = std::fs::read_to_string(file).ok().and_then(|text| text.trim().parse().ok()) {
        offset.store(value, Ordering::Relaxed);
    }
}

impl Clock for MovedClock {
    fn now(&self) -> Ms {
        Ms::new(SystemClock.now().get().saturating_add(self.offset.load(Ordering::Relaxed)))
    }
}

/// The accounts with stand-ins in the place of the outside world: `TEST_BASE_URLS={"turnstile":"http://…","breach_list":"http://…"}`.
/// The bot reads `telegram` from the same variable.
pub fn accounts(env: &Env) -> Result<blance_accounts::Config, Vec<Problem>> {
    let testing = Testing { may_be_local: true, ..Testing::default() };
    let mut config = blance_accounts::Config::from_env_with(env, testing)?;
    let mut read = env.reader();
    let bases = read.maybe::<String>("TEST_BASE_URLS");
    let bases = bases.map(|text| serde_json::from_str::<BTreeMap<String, String>>(&text));
    let bases = match bases.transpose() {
        Ok(bases) => bases.unwrap_or_default(),
        Err(_) => {
            read.problem("TEST_BASE_URLS", "write JSON such as {\"turnstile\":\"http://127.0.0.1:1\"}");
            BTreeMap::default()
        }
    };
    if let (Some(keys), Some(base)) = (&mut config.turnstile, bases.get("turnstile")) {
        keys.address = format!("{base}/turnstile/v0/siteverify");
    }
    // Without a stand-in nothing is asked: a test never goes to the internet.
    config.breach_list = bases.get("breach_list").cloned();
    read.build(|| Some(config))
}

/// A `:0` in `SITE_URL` or `API_URL` means the port that the customers' door got.
pub fn with_real_port(env: Env, port: u16) -> Env {
    let mut read = env.reader();
    let names = ["SITE_URL", "API_URL"].map(|name| (name, read.maybe::<String>(name)));
    drop(read);
    let real = names.into_iter().filter_map(|(name, value)| {
        let start = value?.strip_suffix(":0")?.to_owned();
        Some((name, format!("{start}:{port}")))
    });
    let real: Vec<_> = real.collect();
    env.and(real)
}

/// `--ready-file`: written when every door answers, in one step.
pub fn say_ready(file: &Path, at: Addresses, instance: &str) -> std::io::Result<()> {
    let text = json!({
        "public": at.public.port(),
        "ops": at.ops.port(),
        "internal": at.internal.port(),
        "instance": instance,
        "process": std::process::id(),
    });
    let part = file.with_extension("part");
    std::fs::write(&part, text.to_string())?;
    std::fs::rename(part, file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zero_port_becomes_the_real_one() {
        let env = Env::from_pairs([("SITE_URL", "http://localhost:0"), ("API_URL", "http://127.0.0.1:0")]);
        let env = with_real_port(env, 4711);
        let mut read = env.reader();
        assert_eq!(read.need::<String>("SITE_URL").as_deref(), Some("http://localhost:4711"));
        assert_eq!(read.need::<String>("API_URL").as_deref(), Some("http://127.0.0.1:4711"));
    }

    fn read_offset_again(clock: &MovedClock, file: &Path, text: &str) {
        std::fs::write(file, text).unwrap();
        read_offset(file, &clock.offset);
    }

    #[test]
    fn the_file_moves_the_clock() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("clock");
        std::fs::write(&file, "3600000\n").unwrap();
        let env = Env::from_pairs([("TEST_CLOCK_FILE", file.to_str().unwrap())]);
        let clock = MovedClock::from_env(&env).unwrap();
        assert_eq!(clock.moved(), Duration::ZERO, "nothing has waited yet");
        assert!(clock.now() > SystemClock.now().plus(Duration::from_secs(3590)));
        read_offset_again(&clock, &file, "3660000");
        assert_eq!(clock.moved(), Duration::from_secs(60));
    }
}
