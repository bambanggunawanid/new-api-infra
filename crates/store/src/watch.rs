use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

use crate::checkpoint::{Emptied, empty_the_log};
use crate::lock::lock;
use crate::queue::{Alert, Job, Queue, Sure};
use crate::readers::in_one_moment;
use crate::refusals::Counts;
use crate::shared::Shared;
use crate::{Conn, StoreError, Tx, compare, journal, leases, signals};

/// How often the file is asked whether anybody has changed it. Everything that must be known within a second is.
const TICK: Duration = Duration::from_millis(200);
const SECOND: Duration = Duration::from_secs(1);
/// What changes by itself, at midnight in Jakarta or when a key expires, is noticed at the latest after this time.
const MINUTE: Duration = Duration::from_secs(60);
/// SQLite keeps the log below about 16 MB as long as there are moments without readers. From this size on we make one.
const LARGE_LOG: u64 = 48 << 20;
/// So many failures in a row, about ten minutes, before the operators are told.
const TELL_AFTER: u32 = 60;

/// The thread that notices what others do: a second server, a host command, or nobody but the clock.
pub(crate) struct Watcher {
    shared: Arc<Shared>,
    conn: Conn,
    queue: Weak<Queue>,
    stop: Arc<StopSign>,
    /// The last counts of refusals are still on their way.
    is_counting: Arc<AtomicBool>,
    log: Log,
    /// The newest line for the journal that was still waiting a second ago.
    line: Option<i64>,
}

/// The attempts to empty the log.
struct Log {
    next: Instant,
    failures: u32,
}

/// Tells the watcher to end, and wakes it for that.
#[derive(Default)]
pub(crate) struct StopSign {
    is_up: Mutex<bool>,
    raised: Condvar,
}

impl StopSign {
    pub fn raise(&self) {
        *lock(&self.is_up) = true;
        self.raised.notify_all();
    }

    /// Waits. `true`: it was raised.
    fn wait(&self, time: Duration) -> bool {
        let is_up = lock(&self.is_up);
        let waited = self.raised.wait_timeout_while(is_up, time, |is_up| !*is_up);
        *waited.unwrap_or_else(std::sync::PoisonError::into_inner).0
    }
}

impl Watcher {
    pub fn new(shared: Arc<Shared>, conn: Conn, queue: Weak<Queue>, stop: Arc<StopSign>) -> Self {
        let log = Log { next: Instant::now(), failures: 0 };
        Self { shared, conn, queue, stop, is_counting: Arc::default(), log, line: None }
    }

    pub fn run(mut self) {
        let mut version = None;
        let (mut leases_moved, mut to_compare) = (false, false);
        let (mut next_second, mut next_minute) = (Instant::now(), Instant::now() + MINUTE);
        loop {
            // SQLite changes this number when any other connection has committed, in this process or in another one.
            let now = self.conn.pragma_query_value(None, "data_version", |r| r.get::<_, i64>(0)).ok();
            if now != version {
                version = now;
                (leases_moved, to_compare) = (true, true);
                let _inside = self.shared.gate.enter();
                Self::note("snapshots", self.shared.refresh(&self.conn));
                Self::note("signals", signals::newest(&self.conn).map(|newest| self.shared.announce(newest)));
            }
            let at = Instant::now();
            if at >= next_second {
                next_second = at + SECOND;
                if leases_moved {
                    leases_moved = !Self::note("leases", self.look_at_leases(at));
                }
                self.shared
                    .others
                    .store(lock(&self.shared.liveness).others(&self.shared.instance, at), Ordering::Relaxed);
                self.write_refusals();
                Self::note("journal", self.hand_over_what_was_left());
                if at >= next_minute {
                    next_minute = at + MINUTE;
                    to_compare = true;
                }
                if to_compare {
                    let _inside = self.shared.gate.enter();
                    match in_one_moment(&self.conn, |c| compare::all(&self.shared.bus, c)) {
                        Ok(complete) => to_compare = !complete,
                        Err(error) => tracing::warn!(%error, "live views could not be compared"),
                    }
                }
                self.measure();
            }
            self.keep_the_log_small(at);
            if self.stop.wait(TICK) {
                return;
            }
        }
    }

    /// Reports a failure. Whatever failed is tried again when the file changes the next time.
    fn note(what: &str, result: Result<(), StoreError>) -> bool {
        match result {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(what, %error, "could not be read again");
                false
            }
        }
    }

    fn look_at_leases(&self, at: Instant) -> Result<(), StoreError> {
        let all = leases::read_all(&self.conn)?;
        let active = leases::read_active(&self.conn)?;
        lock(&self.shared.liveness).look(all, at);
        self.shared.active.store(active.as_deref() == Some(self.shared.instance.as_str()), Ordering::Relaxed);
        Ok(())
    }

    /// Sends the refusals of the last second to the writer, unless those of the second before are still waiting.
    fn write_refusals(&self) {
        if self.is_counting.load(Ordering::Acquire) {
            return;
        }
        let (Some(queue), Some(counts)) = (self.queue.upgrade(), self.shared.refusals.take()) else { return };
        self.is_counting.store(true, Ordering::Release);
        let work = Flush { counts, is_counting: Some(self.is_counting.clone()) };
        if queue.send(Job::Sure(Box::new(work))).is_err() {
            tracing::warn!("the last refusals were not counted");
        }
    }

    /// A line that has waited for more than a second was left behind by a process that ended before its journal had it, or
    /// that has none.
    fn hand_over_what_was_left(&mut self) -> Result<(), StoreError> {
        if self.shared.hook.get().is_none() {
            return Ok(());
        }
        let newest = journal::newest(&self.conn)?;
        if let (Some(until), Some(_), Some(queue)) = (self.line, newest, self.queue.upgrade()) {
            let _ = queue.send(Job::Lines { until });
        }
        self.line = newest;
        Ok(())
    }

    /// Empties the log when it has grown large, or when somebody wanted it empty and a reader was in the way.
    fn keep_the_log_small(&mut self, at: Instant) {
        let size = self.shared.wal_bytes();
        let wanted = &self.shared.wants_checkpoint;
        let is_wanted = wanted.load(Ordering::Relaxed);
        if at < self.log.next || (size < LARGE_LOG && !is_wanted) {
            return;
        }
        let Some(queue) = self.queue.upgrade() else { return };
        // Taken back before the attempt: a wish that comes while it runs may be about something newer.
        wanted.store(false, Ordering::Relaxed);
        if let Emptied::Now(Ok(true)) = empty_the_log(&self.shared, &queue) {
            self.log.failures = 0;
            return;
        }
        wanted.fetch_or(is_wanted, Ordering::Relaxed);
        // Each attempt keeps new reads waiting for a moment, so they become rarer.
        self.log.failures = self.log.failures.saturating_add(1);
        self.log.next = Instant::now() + SECOND * self.log.failures.min(10);
        if self.log.failures == TELL_AFTER {
            let megabytes = size >> 20;
            tracing::error!(megabytes, "the log of the database cannot be emptied");
            let what = format!(
                "The log of the database has {megabytes} MB and cannot be emptied, because something has been reading \
                 for ten minutes. If this goes on, the disk fills up."
            );
            let day = self.shared.clock.now().get() / 86_400_000;
            let _ = queue.send(Job::Sure(Box::new(Alert { dedupe: format!("log:{day}"), what })));
        }
    }

    fn measure(&self) {
        if let Some(queue) = self.queue.upgrade() {
            metrics::gauge!("db_queue_length").set(queue.length() as f64);
        }
        metrics::gauge!("db_wal_bytes").set(self.shared.wal_bytes() as f64);
    }
}

/// Counts of refusals on their way into the table.
pub(crate) struct Flush {
    pub counts: Counts,
    pub is_counting: Option<Arc<AtomicBool>>,
}

impl Sure for Flush {
    fn run(&mut self, tx: &Tx) -> Result<(), StoreError> {
        self.counts.write(tx)
    }

    fn committed(self: Box<Self>) {
        if let Some(is_counting) = self.is_counting {
            is_counting.store(false, Ordering::Release);
        }
    }

    fn describe(&self) -> String {
        "counts of refused requests".to_owned()
    }
}
