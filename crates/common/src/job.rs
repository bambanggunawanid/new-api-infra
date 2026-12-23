use std::fmt;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use futures_util::FutureExt as _;
use futures_util::future::BoxFuture;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::{Ms, wib};

/// When a job runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Schedule {
    /// Again this long after it finished.
    Every(Duration),
    /// Once a day at this time in Jakarta.
    DailyWib { hour: u32, minute: u32 },
}

impl Schedule {
    /// The next moment a job is due when it last ran at `last` (`None`: never).
    pub fn next(self, last: Option<Ms>, now: Ms) -> Ms {
        match (self, last) {
            (Self::Every(_), None) => now,
            (Self::Every(pause), Some(last)) => last.plus(pause),
            (Self::DailyWib { hour, minute }, last) => {
                let offset = Duration::from_secs(u64::from(hour) * 3_600 + u64::from(minute) * 60);
                let today = wib::day_start(now).plus(offset);
                match last {
                    // Missed while the server was down: run now. Never ran on a fresh server: wait for the time.
                    Some(last) if last < today => today,
                    None if now <= today => today,
                    _ => wib::next_day(now).plus(offset),
                }
            }
        }
    }
}

/// What a job does. An error text goes to the log and to the operator's health page.
pub type Run = Arc<dyn Fn(Ms) -> BoxFuture<'static, Result<(), String>> + Send + Sync>;

/// Work that a crate wants done regularly. The server runs it.
#[derive(Clone)]
pub struct Job {
    pub name: &'static str,
    pub when: Schedule,
    /// Only on the server that holds the lease `active`; two servers overlap in every deploy.
    pub active_only: bool,
    pub run: Run,
}

impl Job {
    /// A job that must not run on two servers at once.
    pub fn active<F, R>(name: &'static str, when: Schedule, run: F) -> Self
    where
        F: Fn(Ms) -> R + Send + Sync + 'static,
        R: Future<Output = Result<(), String>> + Send + 'static,
    {
        Self { name, when, active_only: true, run: Arc::new(move |now| run(now).boxed()) }
    }

    /// A job that every server runs for itself.
    pub fn everywhere<F, R>(name: &'static str, when: Schedule, run: F) -> Self
    where
        F: Fn(Ms) -> R + Send + Sync + 'static,
        R: Future<Output = Result<(), String>> + Send + 'static,
    {
        Self { active_only: false, ..Self::active(name, when, run) }
    }
}

impl fmt::Debug for Job {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Job({}, {:?}, active_only: {})", self.name, self.when, self.active_only)
    }
}

/// Ends the background work of a program in order. Every spawned task belongs to one; none is left behind.
#[derive(Clone, Debug, Default)]
pub struct Stop {
    token: CancellationToken,
    tasks: TaskTracker,
}

impl Stop {
    pub fn new() -> Self {
        Self::default()
    }

    /// Runs a task that ends when [`Stop::now`] is called. The task is dropped at its next await point.
    pub fn spawn<F: Future<Output = ()> + Send + 'static>(&self, task: F) {
        let token = self.token.clone();
        self.tasks.spawn(async move {
            tokio::select! {
                () = token.cancelled() => {}
                () = task => {}
            }
        });
    }

    /// Runs a task that must finish by itself, for example one that stores a payment.
    pub fn spawn_to_the_end<F: Future<Output = ()> + Send + 'static>(&self, task: F) {
        self.tasks.spawn(task);
    }

    /// Tells everybody to stop.
    pub fn now(&self) {
        self.token.cancel();
        self.tasks.close();
    }

    pub fn is_stopping(&self) -> bool {
        self.token.is_cancelled()
    }

    /// Returns when somebody has called [`Stop::now`].
    pub async fn stopping(&self) {
        self.token.cancelled().await;
    }

    /// Waits until every task has ended. `false`: some were still running after `most`.
    pub async fn wait(&self, most: Duration) -> bool {
        tokio::time::timeout(most, self.tasks.wait()).await.is_ok()
    }

    /// How many tasks are running. The soak test expects it to return to its start.
    pub fn running(&self) -> usize {
        self.tasks.len()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    fn at(text: &str) -> Ms {
        Ms::parse(text).unwrap()
    }

    #[test]
    fn a_daily_job_runs_at_its_time_in_jakarta_and_catches_up_once() {
        let three = Schedule::DailyWib { hour: 3, minute: 0 }; // 20:00 UTC the day before
        let morning = at("2026-12-23T01:00:00Z"); // 08:00 WIB
        assert_eq!(three.next(None, morning), at("2026-12-23T20:00:00Z"));
        assert_eq!(three.next(Some(at("2026-12-22T20:00:01Z")), morning), at("2026-12-23T20:00:00Z"));
        // The server was down last night: due at once.
        assert!(three.next(Some(at("2026-12-21T20:00:01Z")), morning) <= morning);
        // A fresh server at 01:00 WIB waits for 03:00 of the same day.
        assert_eq!(three.next(None, at("2026-12-22T18:00:00Z")), at("2026-12-22T20:00:00Z"));
    }

    #[test]
    fn a_regular_job_runs_at_once_and_then_after_its_pause() {
        let every = Schedule::Every(Duration::from_secs(10));
        assert_eq!(every.next(None, Ms::new(5)), Ms::new(5));
        assert_eq!(every.next(Some(Ms::new(5)), Ms::new(6)), Ms::new(10_005));
    }

    #[tokio::test]
    async fn stopping_ends_loops_and_lets_careful_tasks_finish() {
        let stop = Stop::new();
        let done = Arc::new(AtomicU32::new(0));
        stop.spawn(std::future::pending());
        let count = done.clone();
        let (finish, wait) = tokio::sync::oneshot::channel::<()>();
        stop.spawn_to_the_end(async move {
            let _ = wait.await;
            count.fetch_add(1, Ordering::SeqCst);
        });
        assert_eq!(stop.running(), 2);
        assert!(!stop.wait(Duration::from_millis(10)).await);
        stop.now();
        assert!(!stop.wait(Duration::from_millis(50)).await, "the careful task still runs");
        assert!(stop.is_stopping());
        finish.send(()).unwrap();
        assert!(stop.wait(Duration::from_secs(5)).await);
        assert_eq!((done.load(Ordering::SeqCst), stop.running()), (1, 0));
    }

    #[tokio::test]
    async fn a_job_carries_its_work() {
        let job = Job::active("purge", Schedule::Every(Duration::from_secs(1)), |now| async move {
            if now.get() > 0 { Ok(()) } else { Err("no time".to_owned()) }
        });
        assert_eq!((job.run)(Ms::new(1)).await, Ok(()));
        assert_eq!((job.run)(Ms::new(0)).await, Err("no time".to_owned()));
        assert_eq!(format!("{job:?}"), "Job(purge, Every(1s), active_only: true)");
        assert!(!Job::everywhere("beat", job.when, |_| async { Ok(()) }).active_only);
    }
}
