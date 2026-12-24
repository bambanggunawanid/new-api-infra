//! Only with the feature `testing`: what an end-to-end test sets around the finished program (80-server.md 5).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use blance_common::{Clock, Env, Ms, Problem, SystemClock};

use crate::Config;

const LOOK: Duration = Duration::from_millis(50);

/// The real time, moved by the number of milliseconds in the file `TEST_CLOCK_FILE`.
#[derive(Clone, Debug, Default)]
pub struct MovedClock(Arc<AtomicI64>);

impl MovedClock {
    /// Without the setting the time is the real one.
    pub fn from_env(env: &Env) -> std::io::Result<Self> {
        let clock = Self::default();
        let Some(file) = env.reader().maybe::<PathBuf>("TEST_CLOCK_FILE") else { return Ok(clock) };
        read(&file, &clock.0);
        // The thread ends with the clock.
        let offset = Arc::downgrade(&clock.0);
        let look = move || {
            while let Some(offset) = offset.upgrade() {
                read(&file, &offset);
                drop(offset);
                std::thread::sleep(LOOK);
            }
        };
        std::thread::Builder::new().name("test-clock".to_owned()).spawn(look)?;
        Ok(clock)
    }
}

impl Clock for MovedClock {
    fn now(&self) -> Ms {
        Ms::new(SystemClock.now().get().saturating_add(self.0.load(Ordering::Relaxed)))
    }
}

/// A file that is just being written keeps the last value.
fn read(file: &Path, offset: &AtomicI64) {
    if let Some(value) = std::fs::read_to_string(file).ok().and_then(|text| text.trim().parse().ok()) {
        offset.store(value, Ordering::Relaxed);
    }
}

/// `TEST_BASE_URLS={"telegram":"http://127.0.0.1:1"}`, the same variable as the server's.
pub fn stand_ins(env: &Env, config: Config) -> Result<Config, Vec<Problem>> {
    let mut read = env.reader();
    let Some(text) = read.maybe::<String>("TEST_BASE_URLS") else { return Ok(config) };
    match serde_json::from_str::<BTreeMap<String, String>>(&text) {
        Ok(bases) => Ok(match bases.get("telegram") {
            Some(address) => config.with_telegram(address),
            None => config,
        }),
        Err(_) => Err(vec![Problem { name: "TEST_BASE_URLS".to_owned(), text: "write JSON".to_owned() }]),
    }
}
