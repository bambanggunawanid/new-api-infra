//! Real processes on one file: two that work at once, and one that is killed with SIGKILL.
//!
//! The program of these tests starts itself again; what the new process does is in the variable `STORE_WORKER`. It tells
//! on its output what it was told by the store, and only that: an answer that was printed must be in the database.

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use blance_common::{KeyId, SystemClock, UserId, random_base62, random_bytes};
use blance_money::{Ask, Micros, Usage};
use blance_shapes::CapPeriod;
use blance_store::ledger::{
    self, Admission, Credit, CreditFrom, Debit, DebitFor, LedgerError, Outcome, Reserve, Settle,
};
use blance_store::{Admitted, Options, Store, StoreError, inspect, new_instance};
use proptest::strategy::{Strategy as _, ValueTree as _};
use proptest::test_runner::TestRunner;

use crate::common::*;
use crate::model::{Source, Step, step};

fn open(path: &Path) -> Store {
    let options = Options { masters: masters(), clock: Arc::new(SystemClock), instance: new_instance() };
    Store::open(path, options).unwrap()
}

/// A shop whose first customer has enough for everything these tests do.
async fn rich_shop(path: &Path) -> Store {
    let store = open(path);
    store
        .write(|tx| {
            shop(tx)?;
            add_credit(tx, UserId(1), RP(500_000_000))?;
            ledger::set_cap(tx, KeyId(1), RP(400_000_000), CapPeriod::Month, tx.now())?;
            for (user, period) in [(1, CapPeriod::Day), (1, CapPeriod::Total), (2, CapPeriod::Week)] {
                key(tx, UserId(user), RP(20_000), period)?;
            }
            Ok::<_, StoreError>(())
        })
        .await
        .unwrap();
    store
}

/// Another process with this same program.
struct Worker {
    child: Child,
    lines: JoinHandle<Vec<String>>,
    began: mpsc::Receiver<()>,
}

impl Worker {
    fn start(work: &str, path: &Path) -> Self {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "processes::worker", "--nocapture"])
            .env("STORE_WORKER", work)
            .env("STORE_FILE", path)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let (begin, began) = mpsc::channel();
        let lines = std::thread::spawn(move || {
            let mut lines = Vec::new();
            for line in output.lines().map_while(Result::ok) {
                // The test harness writes to the same place.
                if let Some((_, told)) = line.split_once('@') {
                    lines.push(told.to_owned());
                    let _ = begin.send(());
                }
            }
            lines
        });
        Self { child, lines, began }
    }

    /// Kills it so long after its first answer, and returns what it had said until then.
    fn kill_after(mut self, time: Duration) -> Vec<String> {
        self.began.recv_timeout(Duration::from_secs(20)).unwrap();
        std::thread::sleep(time);
        self.child.kill().unwrap();
        self.child.wait().unwrap();
        self.lines.join().unwrap()
    }

    fn finish(mut self) -> Vec<String> {
        let status = self.child.wait().unwrap();
        let lines = self.lines.join().unwrap();
        assert!(status.success(), "{lines:?}");
        lines
    }
}

fn say(line: &str) {
    println!("@{line}");
}

/// Not a test of its own: the work of the other process.
#[test]
#[ignore = "started by the tests of this file"]
fn worker() {
    let (Ok(work), Ok(path)) = (std::env::var("STORE_WORKER"), std::env::var("STORE_FILE")) else { return };
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    runtime.block_on(async {
        let store = open(Path::new(&path));
        store.go_live(&work).await.unwrap();
        match work.split_once(':') {
            Some(("steps", steps)) => random_steps(store, steps.parse().unwrap()).await,
            _ => sell_until_killed(store).await,
        }
    });
}

/// Sixteen customers' tools at once, for ever.
async fn sell_until_killed(store: Store) {
    say(&format!("I {}", store.instance()));
    let tasks = (0..16u64).map(|n| {
        let store = store.clone();
        tokio::spawn(async move {
            for round in 0u64.. {
                let Admitted::Running(running) = store.reserve(store.slot().unwrap(), want(output(100))).await.unwrap()
                else {
                    panic!("refused")
                };
                let request = running.request;
                let id = request.0;
                say(&format!("R {id}"));
                if n == 0 {
                    // One tool in the middle of a long answer when the server dies.
                    std::future::pending::<()>().await;
                }
                let settled = running.settle(used(request, (n * 7 + round) % 100)).await.unwrap();
                say(&format!("S {id} {}", settled.cost.get()));
                if round % 4 == 0 {
                    let form = random_base62(22);
                    let reference = form.clone();
                    let credit = store.write(move |tx| {
                        let from = CreditFrom::Add { form, note: note(tx, UserId(2))? };
                        ledger::credit(tx, &Credit { user: UserId(2), from, amount: RP(5), actor: "test".to_owned() })
                    });
                    credit.await.unwrap();
                    say(&format!("C form:{reference}"));
                }
            }
        })
    });
    for task in tasks.collect::<Vec<_>>() {
        task.await.unwrap();
    }
}

/// Everything that was acknowledged is there, and the sums are right before and after its holds are released. Returns how
/// many holds came back.
async fn check_the_dead(store: &Store, lines: &[String]) -> u64 {
    let mut instance = String::new();
    let (mut reserved, mut settled, mut credited) = (Vec::new(), HashMap::new(), Vec::new());
    for line in lines {
        match line.split(' ').collect::<Vec<_>>()[..] {
            ["I", name] => name.clone_into(&mut instance),
            ["R", request] => reserved.push(request.parse::<i64>().unwrap()),
            ["S", request, cost] => _ = settled.insert(request.parse::<i64>().unwrap(), cost.parse::<i64>().unwrap()),
            ["C", reference] => credited.push(reference.to_owned()),
            _ => panic!("{line}"),
        }
    }
    let (requests, forms, sound) = store
        .read(|c| {
            let mut statement = c.prepare("SELECT id, state, cost FROM requests")?;
            let requests = statement
                .query_map((), |r| Ok((r.get::<_, i64>(0)?, (r.get::<_, String>(1)?, r.get::<_, i64>(2)?))))?
                .collect::<Result<HashMap<_, _>, _>>()?;
            let mut statement = c.prepare("SELECT ref FROM ledger")?;
            let forms = statement.query_map((), |r| r.get(0))?.collect::<Result<Vec<String>, _>>()?;
            Ok::<_, StoreError>((requests, forms, ledger::check(c)?))
        })
        .await
        .unwrap();
    assert!(sound.is_empty(), "{sound:?}");
    for request in reserved {
        assert!(requests.contains_key(&request), "request {request} was accepted and is not there");
    }
    for (request, cost) in settled {
        assert_eq!(requests[&request], ("ok".to_owned(), cost), "request {request}");
    }
    for form in credited {
        assert!(forms.contains(&form), "{form} was credited and is not there");
    }

    let held = instance.clone();
    let released = store
        .write(move |tx| {
            let open: u64 =
                tx.query_row("SELECT count(*) FROM holds WHERE instance = ?1", [&held], |r| r.get::<_, u32>(0))?.into();
            let released = ledger::release_lost(tx, &held)?;
            Ok::<_, StoreError>((open, released, ledger::check(tx)?))
        })
        .await
        .unwrap();
    assert!(released.0 == released.1 && released.2.is_empty(), "{released:?}");
    released.1
}

/// Kills so many servers, one after the other, while this process works on the same file.
async fn kill_servers(times: u32) {
    let folder = folder();
    let path = folder.path().join("blance.db");
    let store = rich_shop(&path).await;
    let survivor = store.clone();
    let working = tokio::spawn(async move {
        let mut spent = Micros::ZERO;
        while let Some(slot) = survivor.slot() {
            let Ok(Admitted::Running(running)) = survivor.reserve(slot, want(output(100))).await else { break };
            let settle = used(running.request, 33);
            spent += running.settle(settle).await.unwrap().cost;
        }
        spent
    });
    let mut released = 0;
    for round in 0..times {
        let worker = Worker::start("blue", &path);
        let time = Duration::from_micros(u64::from(u16::from_le_bytes(random_bytes())) * 3);
        let lines = tokio::task::spawn_blocking(move || worker.kill_after(time)).await.unwrap();
        println!("round {round}: killed after {time:?} and {} answers", lines.len());
        released += check_the_dead(&store, &lines).await;
    }
    println!("{released} holds came back");
    assert!(released > 0);
    let shared = store.clone();
    store.close().await.unwrap();
    assert!(working.await.unwrap().is_positive());
    drop(shared);
    // A copy as after a power cut: everything is in the file and its log.
    let after = open(&path);
    let copy = folder.path().join("copy.db");
    after.backup_into(&copy).await.unwrap();
    let seen = inspect(&copy, after.now()).unwrap();
    assert!(seen.is_good(), "{seen:?}");
    let held: i64 = after
        .read(|c| Ok::<_, StoreError>(c.query_row("SELECT sum(held) FROM wallets", (), |r| r.get(0))?))
        .await
        .unwrap();
    assert_eq!(held, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn money_3_3_nothing_acknowledged_is_missing_after_a_kill() {
    kill_servers(5).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "takes a minute"]
async fn money_3_3_nothing_acknowledged_is_missing_after_100_kills() {
    kill_servers(100).await;
}

/// The whole rule in real time: nobody says that the server is dead, its lease just stops moving.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "takes a minute"]
async fn money_3_3_the_holds_of_a_killed_server_come_back_after_45_seconds() {
    let folder = folder();
    let path = folder.path().join("blance.db");
    let store = rich_shop(&path).await;
    store.go_live("green").await.unwrap();
    let worker = Worker::start("blue", &path);
    tokio::task::spawn_blocking(move || worker.kill_after(Duration::from_millis(300))).await.unwrap();
    let start = Instant::now();
    let released = loop {
        match store.release_lost().await.unwrap() {
            0 => tokio::time::sleep(Duration::from_millis(200)).await,
            released => break released,
        }
        assert!(start.elapsed() < Duration::from_secs(55), "they are still held");
    };
    println!("{released} holds came back after {:?}", start.elapsed());
    assert!(start.elapsed() > Duration::from_secs(39), "the last beat was up to 5 s before the kill");
    let (held, violations): (i64, _) = store
        .read(|c| {
            let held = c.query_row("SELECT count(*) FROM holds", (), |r| r.get(0))?;
            Ok::<_, StoreError>((held, ledger::check(c)?))
        })
        .await
        .unwrap();
    assert!(held == 0 && violations.is_empty(), "{held} {violations:?}");
    assert_eq!(store.servers().iter().filter(|(_, alive)| *alive).count(), 1);
}

/// What one customer was charged, given and had taken, as far as this process was told.
#[derive(Clone, Copy, Debug, Default)]
struct Told {
    cost: i64,
    credit: i64,
    debit: i64,
}

/// Random steps of four tasks at once on the same customers and keys that another process works on.
async fn random_steps(store: Store, steps: usize) {
    let mut runner = TestRunner::default();
    let tasks: Vec<_> = (0..4)
        .map(|_| {
            let strategy = step();
            let steps: Vec<Step> = (0..steps / 4).map(|_| strategy.new_tree(&mut runner).unwrap().current()).collect();
            let store = store.clone();
            tokio::spawn(async move {
                let mut told = [Told::default(); 2];
                let mut running = Vec::new();
                for (n, step) in steps.into_iter().enumerate() {
                    one_step(&store, step, &mut running, &mut told).await;
                    if n % 10 == 0 {
                        let violations = store.read(ledger::check).await.unwrap();
                        assert!(violations.is_empty(), "{violations:?}");
                    }
                }
                for (settle, user) in running {
                    settle_one(&store, settle, user, &mut told).await;
                }
                told
            })
        })
        .collect();
    for task in tasks {
        for (user, told) in task.await.unwrap().into_iter().enumerate() {
            say(&format!("T {user} {} {} {}", told.cost, told.credit, told.debit));
        }
    }
    store.close().await.unwrap();
}

async fn settle_one(store: &Store, settle: Settle, user: usize, told: &mut [Told; 2]) {
    let settled = store.write(move |tx| ledger::settle(tx, &settle)).await.unwrap();
    if settled.outcome != Outcome::Nothing {
        told[user].cost += settled.cost.get();
    }
}

async fn one_step(store: &Store, step: Step, running: &mut Vec<(Settle, usize)>, told: &mut [Told; 2]) {
    let key_id = |key: usize| KeyId(i64::try_from(key).unwrap() + 1);
    let user_id = |user: usize| UserId(i64::try_from(user).unwrap() + 1);
    match step {
        Step::Reserve { key, input, asked, .. } => {
            let ask = Ask { input: RP(input), output_rate: RATE, asked, floor: asked.min(4_096) };
            let reserve = Reserve { key: key_id(key), ..want(ask) };
            if let Admission::Reserved(held) = store.write(move |tx| ledger::reserve(tx, &reserve)).await.unwrap() {
                let usage = Usage { input: u64::try_from(input).unwrap(), output: held.limit / 2, ..Usage::default() };
                running.push((Settle { usage, ..used(held.request, 0) }, usize::from(key == 3)));
            }
        }
        Step::Resize { which, percent } if !running.is_empty() => {
            let settle = running[which % running.len()].0.clone();
            let resized = store.write(move |tx| ledger::resize(tx, settle.request, RP(percent * 50))).await;
            resized.unwrap();
        }
        Step::Settle { which, ending, bill, .. } if !running.is_empty() => {
            let (settle, user) = running.swap_remove(which % running.len());
            settle_one(store, Settle { ending, bill, ..settle }, user, told).await;
        }
        Step::Credit { user, micros, from } if from != Source::Gift => {
            store
                .write(move |tx| {
                    let user = user_id(user);
                    let from = CreditFrom::Add { form: random_base62(22), note: note(tx, user)? };
                    ledger::credit(tx, &Credit { user, from, amount: Micros::new(micros), actor: "test".to_owned() })
                })
                .await
                .unwrap();
            told[user].credit += micros;
        }
        Step::Debit { user, micros, .. } => {
            let result = store
                .write(move |tx| {
                    let user = user_id(user);
                    let why = DebitFor::Take { form: random_base62(22), note: note(tx, user)? };
                    ledger::debit(tx, &Debit { user, why, amount: Micros::new(micros), actor: "test".to_owned() })
                })
                .await;
            match result {
                Ok(_) => told[user].debit += micros,
                Err(LedgerError::NotFree { .. }) => {}
                Err(error) => panic!("{error:?}"),
            }
        }
        Step::SetCap { key, micros, period, .. } => {
            let set =
                move |tx: &blance_store::Tx| ledger::set_cap(tx, key_id(key), Micros::new(micros), period, tx.now());
            store.write(set).await.unwrap();
        }
        // The other server is taken for dead while it works: its settlements come late.
        Step::TakenForDead => {
            store
                .write(|tx| {
                    let sql = "SELECT instance FROM holds WHERE instance <> ?1 LIMIT 1";
                    let mut statement = tx.prepare(sql)?;
                    let other: Option<String> =
                        statement.query_map([tx.instance()], |r| r.get(0))?.next().transpose()?;
                    other.map_or(Ok(0), |other| ledger::release_lost(tx, &other))
                })
                .await
                .unwrap();
        }
        _ => {}
    }
}

/// Two processes make so many random steps each. Afterwards the database has exactly what both were told.
async fn two_processes(steps: usize) {
    let folder = folder();
    let path = folder.path().join("blance.db");
    let store = rich_shop(&path).await;
    let balances = async || {
        store
            .read(|c| {
                let wallet = |user| ledger::wallet(c, UserId(user)).map(|w| (w.balance.get(), w.held.get()));
                Ok::<_, StoreError>([wallet(1)?, wallet(2)?])
            })
            .await
            .unwrap()
    };
    let before = balances().await;
    let workers = [(); 2].map(|()| Worker::start(&format!("steps:{steps}"), &path));
    let mut told = [Told::default(); 2];
    for worker in workers {
        for line in tokio::task::spawn_blocking(move || worker.finish()).await.unwrap() {
            let numbers: Vec<i64> = line.split(' ').skip(1).map(|n| n.parse().unwrap()).collect();
            let sum = &mut told[usize::try_from(numbers[0]).unwrap()];
            (sum.cost, sum.credit, sum.debit) =
                (sum.cost + numbers[1], sum.credit + numbers[2], sum.debit + numbers[3]);
        }
    }
    println!("{told:?}");
    for (user, (balance, held)) in balances().await.into_iter().enumerate() {
        let Told { cost, credit, debit } = told[user];
        assert_eq!((balance, held), (before[user].0 + credit - debit - cost, 0), "customer {user}");
        assert!(cost > 0 && credit > 0 && debit > 0);
    }
    let violations = store.read(ledger::check).await.unwrap();
    assert!(violations.is_empty(), "{violations:?}");
    let late: i64 = store
        .read(|c| {
            let sql = "SELECT count(*) FROM outbox WHERE dedupe_key LIKE 'late:%'";
            Ok::<_, StoreError>(c.query_row(sql, (), |r| r.get(0))?)
        })
        .await
        .unwrap();
    println!("{late} late settlements");
}

#[tokio::test]
async fn two_processes_on_one_file_agree_with_everything_they_were_told() {
    two_processes(400).await;
}

/// Together these are 100 000 steps.
macro_rules! long {
    ($($name:ident)*) => {$(
        #[tokio::test]
        #[ignore = "takes a minute"]
        async fn $name() {
            two_processes(6_250).await;
        }
    )*};
}

long!(two_processes_long_1 two_processes_long_2 two_processes_long_3 two_processes_long_4
      two_processes_long_5 two_processes_long_6 two_processes_long_7 two_processes_long_8);
