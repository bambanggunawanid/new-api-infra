//! Another process with this same program. What it does is in the variable `STORE_WORKER`; what it has to say goes to its
//! output, in lines that begin with `@`.

use std::io::{BufRead as _, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use blance_common::{KeyId, SystemClock, UserId};
use blance_shapes::CapPeriod;
use blance_store::names::StateBy;
use blance_store::{Admitted, Options, Store, StoreError, jobs, ledger, new_instance};

use crate::common::*;
use crate::processes::{random_steps, sell_until_killed};

pub fn system() -> Options {
    Options { masters: masters(), clock: Arc::new(SystemClock), instance: new_instance() }
}

pub fn open(path: &Path) -> Store {
    Store::open(path, system()).unwrap()
}

/// A folder on the real disk.
pub fn on_disk() -> tempfile::TempDir {
    tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap()
}

/// A shop whose first customer has enough for everything these tests do.
pub async fn rich_shop(path: &Path) -> Store {
    let store = open(path);
    let made = store.write(|tx| {
        shop(tx)?;
        add_credit(tx, UserId(1), RP(500_000_000))?;
        ledger::set_cap(tx, KeyId(1), RP(400_000_000), CapPeriod::Month, tx.now())?;
        for (user, period) in [(1, CapPeriod::Day), (1, CapPeriod::Total), (2, CapPeriod::Week)] {
            key(tx, UserId(user), RP(20_000), period)?;
        }
        Ok::<_, StoreError>(())
    });
    made.await.unwrap();
    store
}

pub struct Worker {
    child: Child,
    lines: Receiver<String>,
}

impl Worker {
    pub fn start(work: &str, path: &Path) -> Self {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "worker::worker", "--nocapture"])
            .env("STORE_WORKER", work)
            .env("STORE_FILE", path)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let (say, lines) = channel();
        std::thread::spawn(move || {
            for line in output.lines().map_while(Result::ok) {
                // The test harness writes to the same place.
                if let Some((_, told)) = line.split_once('@') {
                    let _ = say.send(told.to_owned());
                }
            }
        });
        Self { child, lines }
    }

    /// The next thing it says.
    pub fn next(&self) -> String {
        self.lines.recv_timeout(Duration::from_secs(20)).unwrap()
    }

    /// Waits until it says this.
    pub fn wait_for(&self, line: &str) {
        while self.next() != line {}
    }

    pub fn signal(&self, name: &str) {
        let pid = self.child.id().to_string();
        assert!(Command::new("kill").args([name, &pid]).status().unwrap().success());
    }

    /// Kills it and returns what it had said until then and nobody has heard yet.
    pub fn kill(&mut self) -> Vec<String> {
        let _ = self.child.kill();
        self.child.wait().unwrap();
        self.lines.iter().collect()
    }

    /// Kills it so long after its first answer, and returns everything it had said.
    pub fn kill_after(mut self, time: Duration) -> Vec<String> {
        let first = self.next();
        std::thread::sleep(time);
        std::iter::once(first).chain(self.kill()).collect()
    }

    /// Waits for its end.
    pub fn finish(mut self) -> Vec<String> {
        let lines: Vec<String> = self.lines.iter().collect();
        assert!(self.child.wait().unwrap().success(), "{lines:?}");
        lines
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.kill();
    }
}

pub fn say(line: &str) {
    println!("@{line}");
}

/// Not a test of its own: the work of the other process.
#[test]
#[ignore = "started by other tests"]
fn worker() {
    let (Ok(work), Ok(path)) = (std::env::var("STORE_WORKER"), std::env::var("STORE_FILE")) else { return };
    let path = Path::new(&path);
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    runtime.block_on(async {
        let store = open(path);
        match work.split_once(':') {
            Some(("steps", steps)) => {
                store.go_live("green").await.unwrap();
                random_steps(store, steps.parse().unwrap()).await;
            }
            None if work == "write once" => {
                store.write(|tx| jobs::started(tx, "disk")).await.unwrap();
                say("written");
            }
            None if work == "sell and tell" => sell_and_tell(store).await,
            // Deletes key 1, and stops between the commit and the line in the journal.
            None if work == "close a key" => {
                store.on_closed(|_| {
                    say("committed");
                    std::thread::sleep(Duration::from_secs(20));
                });
                store.write(|tx| ledger::close_key(tx, KeyId(1), StateBy::Customer, None)).await.unwrap();
            }
            None if work == "copy" => {
                say("copying");
                store.backup_into(path.with_extension("copy")).await.unwrap();
                say("copied");
            }
            _ => {
                store.go_live(&work).await.unwrap();
                sell_until_killed(store).await;
            }
        }
    });
}

/// Sells for ever, and tells what each settlement answered.
async fn sell_and_tell(store: Store) {
    say(store.instance());
    store.go_live("green").await.unwrap();
    say("live");
    for n in 0..16 {
        let store = store.clone();
        tokio::spawn(async move {
            for round in 0u64.. {
                let reserved = store.reserve(store.slot().unwrap(), want(output(100))).await;
                let Ok(Admitted::Running(running)) = reserved else {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    continue;
                };
                tokio::time::sleep(Duration::from_millis((n * 7 + round * 11) % 30)).await;
                let settle = used(running.request, 7);
                let settled = running.settle(settle).await.unwrap();
                say(&format!("{:?} {} {}", settled.outcome, settled.cost.get(), settled.absorbed.get()));
            }
        });
    }
    std::future::pending::<()>().await;
}
