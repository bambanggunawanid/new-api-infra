//! Runs the regular work of all crates (80-server.md 2). One loop looks a few times a second at what is due; every round is a
//! task of its own, so a slow provider never holds up the mails. A job never runs beside itself.

mod alerts;
mod holds;
mod ledger;
mod summary;

use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use blance_common::{Job, Ms, Schedule, Stop};
use blance_store::jobs::{finished, last, started};
use blance_store::{Store, StoreError, leases};
use futures_util::FutureExt as _;
use tokio::time::{Instant, sleep};

use crate::House;
use crate::numbers::Numbers;

/// How often the loop looks. Tests move the clock and do not want to wait.
const LOOK: Duration = Duration::from_millis(if cfg!(feature = "testing") { 25 } else { 250 });
/// A round that takes longer is ended. The comparison with a payment provider after a restore is the longest one.
const LONGEST: Duration = Duration::from_secs(30 * 60);
/// Work that is done less often than this waits a moment after the start: first the customers, then the housekeeping.
const SELDOM: Duration = Duration::from_secs(30);
const FIRST_WAIT: Duration = Duration::from_secs(5);
/// Rows of frequent jobs are written at most this often, and at once when their result changes.
const ROW_EVERY: Duration = Duration::from_secs(60);
/// Jobs whose row somebody else writes: whether mail goes out is more than how the last round of a second went.
const OWN_ROW: &[&str] = &[alerts::MAIL];

/// The jobs of this server while it runs.
pub struct Runner {
    looking: Stop,
    rounds: Stop,
}

/// A job and what is known about it.
struct Kept {
    job: Job,
    is_running: AtomicBool,
    state: Mutex<State>,
}

#[derive(Clone, Debug, Default)]
struct State {
    /// When the last round began (daily jobs) or ended.
    last: Option<Ms>,
    /// The result that stands in the table.
    said: Option<Option<String>>,
    said_at: Option<Ms>,
}

/// The work that belongs to no crate below.
pub(crate) fn own(house: &House, numbers: &Numbers) -> Vec<Job> {
    let numbers = numbers.clone();
    vec![
        holds::release(&house.store),
        ledger::check(&house.store),
        alerts::tell(&house.accounts),
        summary::send(&house.store),
        Job::everywhere("metrics", Schedule::Every(Duration::from_secs(10)), move |_| {
            numbers.tidy();
            std::future::ready(Ok(()))
        }),
    ]
}

impl Runner {
    pub fn start(store: &Store, jobs: Vec<Job>) -> Self {
        let runner = Self { looking: Stop::new(), rounds: Stop::new() };
        let begin = store.now();
        let kept: Vec<Arc<Kept>> = jobs.into_iter().map(|job| Arc::new(Kept::new(job, begin))).collect();
        let (store, rounds) = (store.clone(), runner.rounds.clone());
        runner.looking.spawn(async move {
            loop {
                let (now, is_active) = (store.now(), store.is_active());
                for kept in &kept {
                    if (is_active || !kept.job.active_only)
                        && kept.is_due(now)
                        && !kept.is_running.swap(true, Ordering::SeqCst)
                    {
                        rounds.spawn(kept.clone().round(store.clone(), begin));
                    }
                }
                sleep(LOOK).await;
            }
        });
        runner
    }

    /// Begins nothing new and lets running rounds end. Whatever still runs after `most` is dropped at its next wait: every
    /// job can be repeated from any point.
    pub async fn finish(self, most: Duration) {
        self.looking.now();
        let end = Instant::now() + most;
        while self.rounds.running() > 0 && Instant::now() < end {
            sleep(Duration::from_millis(10)).await;
        }
        self.rounds.now();
        self.rounds.wait(Duration::from_secs(5)).await;
    }
}

/// Takes the mark away when a round ends, however it ends.
struct Running(Arc<Kept>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.is_running.store(false, Ordering::SeqCst);
    }
}

impl Kept {
    fn new(job: Job, begin: Ms) -> Self {
        let last = match job.when {
            // "Never" would mean "wait for tomorrow" as soon as the time of day has come.
            Schedule::DailyWib { .. } => Some(begin),
            Schedule::Every(pause) if pause >= SELDOM => Some(begin.plus(FIRST_WAIT).minus(pause)),
            Schedule::Every(_) => None,
        };
        Self { job, is_running: AtomicBool::new(false), state: Mutex::new(State { last, ..State::default() }) }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_due(&self, now: Ms) -> bool {
        is_due(self.job.when, self.state().last, now)
    }

    async fn round(self: Arc<Self>, store: Store, begin: Ms) {
        let _running = Running(self.clone());
        let is_daily = matches!(self.job.when, Schedule::DailyWib { .. });
        if is_daily && !self.claim(&store, begin).await {
            return;
        }
        let doing = async { (self.job.run)(store.now()).await };
        let doing = AssertUnwindSafe(doing).catch_unwind();
        let result = match tokio::time::timeout(LONGEST, doing).await {
            Ok(Ok(result)) => result,
            // The panic hook has written down where.
            Ok(Err(_)) => Err("it found a mistake in the program".to_owned()),
            Err(_) => Err(format!("it was ended after {} minutes", LONGEST.as_secs() / 60)),
        };
        if !is_daily {
            self.state().last = Some(store.now());
        }
        self.say(&store, result.err()).await;
    }

    /// Two servers must not both do what is done once a day, also when the jobs move from one to the other just then.
    async fn claim(&self, store: &Store, begin: Ms) -> bool {
        let (name, when) = (self.job.name, self.job.when);
        let claimed = store.write(move |tx| {
            let before = last(tx, name)?.and_then(|run| run.started_at).unwrap_or(begin);
            let is_ours = leases::is_active(tx)? && is_due(when, Some(before), tx.now());
            if is_ours {
                started(tx, name)?;
            }
            Ok::<_, StoreError>((is_ours, if is_ours { tx.now() } else { before }))
        });
        match claimed.await {
            Ok((is_ours, last)) => {
                self.state().last = Some(last);
                is_ours
            }
            Err(error) => {
                tracing::warn!(job = name, %error, "a job could not begin");
                false
            }
        }
    }

    /// The health page shows the last round of every job. The log only hears about changes.
    async fn say(&self, store: &Store, error: Option<String>) {
        let now = store.now();
        let has_changed = {
            let mut state = self.state();
            let is_new = state.said.as_ref() != Some(&error);
            let is_old = state.said_at.is_none_or(|at| now.since(at) >= ROW_EVERY || at > now);
            if !is_new && !is_old {
                return;
            }
            (state.said, state.said_at) = (Some(error.clone()), Some(now));
            is_new
        };
        let name = self.job.name;
        match &error {
            Some(error) if has_changed => tracing::warn!(job = name, error, "a job failed"),
            Some(_) => {}
            None if has_changed => tracing::debug!(job = name, "a job went well"),
            None => {}
        }
        // Two servers would take turns at the rows of the jobs that both of them run.
        if !store.is_active() || OWN_ROW.contains(&name) {
            return;
        }
        let written = store.write(move |tx| finished(tx, name, error.as_deref(), None)).await;
        if let Err(error) = written {
            tracing::warn!(job = name, %error, "the result of a job was not written down");
        }
    }
}

/// A last round in the future means that the clock was wrong: then the job is due.
fn is_due(when: Schedule, last: Option<Ms>, now: Ms) -> bool {
    last.is_some_and(|last| last > now.plus(FIRST_WAIT)) || when.next(last, now) <= now
}

#[cfg(test)]
mod tests {
    use blance_testkit::{TestDb, eventually};

    use super::*;

    const SOON: Duration = Duration::from_secs(20);
    const THREE: Schedule = Schedule::DailyWib { hour: 3, minute: 0 };

    fn at(text: &str) -> Ms {
        Ms::parse(text).unwrap()
    }

    #[test]
    fn a_clock_that_went_back_does_not_stop_a_job() {
        let minute = Schedule::Every(Duration::from_secs(60));
        let now = at("2026-12-23T07:00:00Z");
        assert!(!is_due(minute, Some(now.minus(Duration::from_secs(59))), now));
        assert!(is_due(minute, Some(now.minus(Duration::from_secs(60))), now));
        assert!(is_due(minute, Some(now.plus(Duration::from_secs(3600))), now));
    }

    #[test]
    fn a_daily_job_waits_for_its_time_and_makes_up_for_a_night_without_a_server() {
        let evening = at("2026-12-23T12:00:00Z");
        assert!(!is_due(THREE, Some(evening), at("2026-12-23T19:59:59Z")));
        assert!(is_due(THREE, Some(evening), at("2026-12-23T20:00:00Z")));
        assert!(is_due(THREE, Some(evening), at("2026-12-24T09:00:00Z")));
    }

    fn counting(name: &'static str, when: Schedule, is_active: bool) -> (Job, Arc<Mutex<u32>>) {
        let count: Arc<Mutex<u32>> = Arc::default();
        let counted = count.clone();
        let work = move |_| {
            *counted.lock().unwrap() += 1;
            std::future::ready(Ok(()))
        };
        let job = if is_active { Job::active(name, when, work) } else { Job::everywhere(name, when, work) };
        (job, count)
    }

    #[tokio::test]
    async fn rule_80_2_a_job_for_one_server_runs_on_the_one_that_has_the_jobs_and_a_daily_one_only_once() {
        let first = TestDb::new();
        let second = first.second();
        for db in [&first, &second] {
            db.store.go_live("blue").await.unwrap();
        }
        assert!(first.store.take_active().await.unwrap());
        let (often, often_1) = counting("often", Schedule::Every(Duration::ZERO), true);
        let (daily, daily_1) = counting("daily", THREE, true);
        let one = Runner::start(&first.store, vec![often, daily]);
        let (often, often_2) = counting("often", Schedule::Every(Duration::ZERO), true);
        let (daily, daily_2) = counting("daily", THREE, true);
        let (own, own_2) = counting("own", Schedule::Every(Duration::ZERO), false);
        let two = Runner::start(&second.store, vec![often, daily, own]);
        eventually(SOON, || {
            let done = *often_1.lock().unwrap() > 2 && *own_2.lock().unwrap() > 2;
            async move { done }
        })
        .await;
        assert_eq!(*often_2.lock().unwrap(), 0);
        first.clock.set(at("2026-12-23T20:00:01Z"));
        eventually(SOON, || {
            let done = *daily_1.lock().unwrap() == 1;
            async move { done }
        })
        .await;
        // The jobs move, and the other server finds that today is done.
        let other = second.store.instance().to_owned();
        first.write(move |tx| leases::make_active(tx, &other)).await;
        assert!(second.store.take_active().await.unwrap());
        let before = *often_2.lock().unwrap();
        eventually(SOON, || {
            let done = *often_2.lock().unwrap() > before + 3;
            async move { done }
        })
        .await;
        assert_eq!((*daily_1.lock().unwrap(), *daily_2.lock().unwrap()), (1, 0));
        one.finish(Duration::from_secs(5)).await;
        two.finish(Duration::from_secs(5)).await;
    }

    #[tokio::test]
    async fn a_job_that_panics_is_named_and_runs_again() {
        let db = TestDb::new();
        db.store.go_live("blue").await.unwrap();
        db.store.take_active().await.unwrap();
        let count: Arc<Mutex<u32>> = Arc::default();
        let counted = count.clone();
        let job = Job::active("shaky", Schedule::Every(Duration::ZERO), move |_| {
            let mut count = counted.lock().unwrap_or_else(PoisonError::into_inner);
            *count += 1;
            assert!(*count != 1, "a secret that nobody may read");
            std::future::ready(Ok(()))
        });
        let runner = Runner::start(&db.store, vec![job]);
        eventually(SOON, || async {
            let run = db.read(|c| last(c, "shaky")).await;
            run.is_some_and(|run| run.error.is_none() && run.ok_at.is_some())
        })
        .await;
        assert!(*count.lock().unwrap_or_else(PoisonError::into_inner) >= 2);
        runner.finish(Duration::from_secs(5)).await;
    }
}
