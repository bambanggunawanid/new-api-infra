use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use tokio::sync::oneshot;

use crate::leases::{self, About};
use crate::queue::{Answer, Job, Sure, guarded};
use crate::{StoreError, Tx, signals};

/// Closures in one commit, at most.
const MOST: usize = 256;
/// A batch that has been collecting for this long is committed, so that its first caller and the other server do not
/// wait for the slowest closure behind it.
const LONGEST: Duration = Duration::from_millis(20);
/// The gap after a commit while another server is alive: SQLite does not queue its writers, so without a gap the one
/// that commits back to back keeps the other one waiting.
const GAP: Duration = Duration::from_millis(1);
/// How long settlements are still tried when every handle was dropped without [`Store::close`](crate::Store::close).
const ORPHANED: Duration = Duration::from_secs(20);
/// Pauses before a settlement is tried again.
const FIRST_PAUSE: Duration = Duration::from_millis(10);
const LONGEST_PAUSE: Duration = Duration::from_secs(1);
/// A closure that holds everybody up for longer than this is named in the log.
const SLOW: Duration = Duration::from_millis(250);

/// The one thread that changes the database (00-overview.md 4).
///
/// It takes whatever waits, runs it in one transaction with a savepoint for each closure, commits, and only then answers.
/// While one commit waits for the disk the next batch collects by itself: there is no timer, and a lone caller never waits
/// for others.
pub(crate) struct Writer {
    pub tx: Tx,
    pub jobs: Receiver<Job>,
    pub length: Arc<AtomicUsize>,
    /// Settlements that have to be tried again, oldest first.
    again: Vec<Again>,
    beat: Option<Beat>,
    stop: Option<(Instant, oneshot::Sender<usize>)>,
    /// Set when every handle is gone: until when settlements are still tried.
    orphaned: Option<Instant>,
}

struct Again {
    job: Box<dyn Sure>,
    at: Instant,
    tries: u32,
}

struct Beat {
    about: About,
    at: Instant,
}

/// What a batch has collected.
#[derive(Default)]
struct Batch {
    answers: Vec<Answer>,
    sure: Vec<(Box<dyn Sure>, u32)>,
    /// The whole transaction is gone, not only a closure.
    broken: Option<StoreError>,
    count: usize,
    /// The lease was renewed in it.
    has_beat: bool,
}

impl Writer {
    pub fn new(tx: Tx, jobs: Receiver<Job>, length: Arc<AtomicUsize>) -> Self {
        Self { tx, jobs, length, again: Vec::new(), beat: None, stop: None, orphaned: None }
    }

    /// Runs until the store is closed and everything queued is answered.
    pub fn run(mut self) {
        while let Next::Work(job) = self.next() {
            self.batch(job);
        }
        let unsettled = self.again.len();
        self.again.clear();
        if self.beat.is_some()
            && let Err(error) = self.alone(leases::leave)
        {
            tracing::warn!(%error, "the lease could not be removed, it will run out by itself");
        }
        // The last connection to leave moves the log into the database file.
        if let Err((_, error)) = self.tx.into_conn().into_inner().close() {
            tracing::warn!(%error, "the database did not close cleanly, nothing is lost");
        }
        if let Some((_, done)) = self.stop {
            let _ = done.send(unsettled);
        }
    }

    /// Waits for something to do.
    fn next(&mut self) -> Next {
        loop {
            let now = Instant::now();
            if self.is_due(now) {
                return Next::Work(None);
            }
            let job = if let Some((until, _)) = &self.stop {
                match self.jobs.try_recv() {
                    Ok(job) => job,
                    Err(_) if self.again.is_empty() || now >= *until => return Next::End,
                    Err(_) => {
                        std::thread::sleep(FIRST_PAUSE);
                        continue;
                    }
                }
            } else {
                match self.jobs.recv_timeout(self.patience(now)) {
                    Ok(job) => job,
                    Err(RecvTimeoutError::Timeout) => continue,
                    // Every handle is gone. Nobody waits for an answer, but settlements still have a chance.
                    Err(RecvTimeoutError::Disconnected) => {
                        let until = *self.orphaned.get_or_insert(now + ORPHANED);
                        if self.again.is_empty() || now >= until {
                            return Next::End;
                        }
                        std::thread::sleep(FIRST_PAUSE);
                        continue;
                    }
                }
            };
            self.length.fetch_sub(1, Ordering::Relaxed);
            return Next::Work(Some(job));
        }
    }

    fn is_due(&self, now: Instant) -> bool {
        self.beat.as_ref().is_some_and(|beat| beat.at <= now) || self.again.iter().any(|again| again.at <= now)
    }

    fn patience(&self, now: Instant) -> Duration {
        let beat = self.beat.iter().map(|beat| beat.at);
        let next = self.again.iter().map(|again| again.at).chain(beat).min();
        next.map_or(Duration::from_secs(3_600), |at| at.saturating_duration_since(now))
    }

    /// One transaction with everything that waits.
    fn batch(&mut self, first: Option<Job>) {
        // These run on their own: they are not a change, or end the loop.
        let first = match first {
            Some(Job::Stop { until, done }) => {
                self.stop = Some((until, done));
                return;
            }
            Some(Job::Checkpoint(answer)) => {
                let _ = answer.send(self.checkpoint());
                return;
            }
            Some(Job::Beat(about, answer)) => {
                let _ = answer.send(self.first_beat(about));
                return;
            }
            other => other,
        };
        let started = Instant::now();
        if let Err(error) = self.tx.run("BEGIN IMMEDIATE") {
            self.could_not_begin(first, &error);
            return;
        }
        let mut batch = Batch::default();
        self.run_beat(&mut batch, started);
        self.run_again(&mut batch, started);
        let mut later = None;
        let mut next = first.or_else(|| if batch.broken.is_none() { self.waiting() } else { None });
        while let Some(job) = next.take() {
            if let Some(error) = &batch.broken {
                // The lease or a repeated settlement took the transaction with it before this job had its turn.
                later = self.turn_away(job, &error.clone());
                break;
            }
            match job {
                Job::Once(once, permit) => {
                    drop(permit);
                    self.run_once(once, &mut batch);
                }
                Job::Sure(sure) => self.run_sure(sure, 0, &mut batch),
                other => {
                    later = Some(other);
                    break;
                }
            }
            if batch.count >= MOST || batch.broken.is_some() || started.elapsed() >= LONGEST {
                break;
            }
            next = self.waiting();
        }
        let result = match batch.broken.take() {
            Some(error) => Err(error),
            None => self.commit(batch.count),
        };
        self.finish(&result, batch);
        if later.is_some() {
            self.batch(later);
        }
    }

    /// Whatever waits in the queue at this moment.
    fn waiting(&self) -> Option<Job> {
        let job = self.jobs.try_recv().ok()?;
        self.length.fetch_sub(1, Ordering::Relaxed);
        Some(job)
    }

    /// There is no transaction for this job. Its caller is told; what must be stored stays. Gives back what is neither.
    fn turn_away(&mut self, job: Job, error: &StoreError) -> Option<Job> {
        match job {
            Job::Once(once, _) => {
                guarded(|| once.refuse(error.clone()));
                None
            }
            Job::Sure(sure) => {
                self.put_back(sure, 0);
                None
            }
            other => Some(other),
        }
    }

    fn commit(&self, count: usize) -> Result<(), StoreError> {
        let started = Instant::now();
        self.tx.run("COMMIT")?;
        metrics::histogram!("db_commit_seconds").record(started.elapsed().as_secs_f64());
        metrics::histogram!("db_ops_per_commit").record(count as f64);
        Ok(())
    }

    /// Nothing went out before this line. Now everybody hears what came of the commit.
    fn finish(&mut self, result: &Result<(), StoreError>, batch: Batch) {
        match result {
            Ok(()) => self.publish(),
            Err(error) => {
                tracing::error!(%error, closures = batch.count, "a commit failed, everything in it was taken back");
                if !self.tx.is_autocommit()
                    && let Err(error) = self.tx.run("ROLLBACK")
                {
                    tracing::error!(%error, "and the transaction could not be ended");
                }
                drop(self.tx.take_after());
                if batch.has_beat
                    && let Some(beat) = &mut self.beat
                {
                    beat.at = Instant::now() + FIRST_PAUSE;
                }
            }
        }
        for answer in batch.answers {
            let result = result.clone();
            // Dropping an answer that nobody waits for runs foreign code.
            guarded(|| answer(result));
        }
        for (job, tries) in batch.sure {
            if result.is_ok() {
                guarded(|| job.committed());
            } else {
                self.put_back(job, tries);
            }
        }
        if self.tx.shared().others.load(Ordering::Relaxed) {
            std::thread::sleep(GAP);
        }
    }

    /// What follows a commit, in this order: snapshots, so that whoever is answered already sees them; the journal, so
    /// that nothing closed is reported before it is written down; events.
    fn publish(&self) {
        let shared = self.tx.shared();
        if self.tx.take_changed()
            && let Err(error) = shared.refresh(&self.tx)
        {
            tracing::error!(%error, "the snapshots could not be renewed");
        }
        let after = self.tx.take_after();
        if !after.closed.is_empty()
            && let Some(hook) = shared.hook.get()
        {
            guarded(|| hook(&after.closed));
        }
        if self.tx.take_signalled()
            && let Ok(newest) = signals::newest(&self.tx)
        {
            shared.announce(newest);
        }
        for (user, event) in after.events {
            shared.bus.emit(user, event);
        }
    }

    fn run_once(&self, once: Box<dyn crate::queue::Once>, batch: &mut Batch) {
        batch.count += 1;
        let (started, origin) = (Instant::now(), once.origin());
        let mark = self.tx.mark();
        self.tx.start();
        if let Err(error) = self.tx.run("SAVEPOINT closure") {
            once.refuse(error.clone());
            batch.broken = Some(error);
            return;
        }
        let done = once.run(&self.tx);
        batch.answers.push(done.answer);
        batch.broken = self.leave(done.keep, mark);
        if started.elapsed() >= SLOW {
            let from = origin.map(ToString::to_string).unwrap_or_default();
            tracing::warn!(from, ms = started.elapsed().as_millis(), "one write kept all others waiting");
        }
    }

    fn run_sure(&mut self, mut sure: Box<dyn Sure>, tries: u32, batch: &mut Batch) {
        batch.count += 1;
        let mark = self.tx.mark();
        self.tx.start();
        let result = match self.tx.run("SAVEPOINT closure") {
            Ok(()) => guarded(|| sure.run(&self.tx)).unwrap_or(Err(StoreError::Panicked)),
            Err(error) => {
                batch.sure.push((sure, tries));
                batch.broken = Some(error);
                return;
            }
        };
        batch.broken = self.leave(result.is_ok(), mark);
        match result {
            Ok(()) => batch.sure.push((sure, tries)),
            Err(error) => {
                if tries.is_multiple_of(60) {
                    tracing::error!(what = sure.describe(), tries, %error, "could not be stored, it will be tried again");
                }
                self.put_back(sure, tries);
            }
        }
    }

    /// Ends the savepoint of a closure: keeps its changes, or takes back exactly these. Returns an error when more than
    /// the closure is lost.
    fn leave(&self, keep: bool, mark: crate::conn::Mark) -> Option<StoreError> {
        // A full disk or a failed read makes SQLite take back everything, and a closure could have ended the transaction
        // itself. Then the neighbours' changes are gone too, and nobody may be told that they were stored.
        if self.tx.is_autocommit() {
            return Some(StoreError::Io("the transaction ended before its time".to_owned()));
        }
        if !keep {
            self.tx.forget_since(mark);
            if let Err(error) = self.tx.run("ROLLBACK TO closure") {
                return Some(error);
            }
        }
        if let Err(error) = self.tx.run("RELEASE closure") {
            return Some(error);
        }
        self.tx.write_alerts();
        None
    }

    fn put_back(&mut self, job: Box<dyn Sure>, tries: u32) {
        let pause = FIRST_PAUSE.saturating_mul(1 << tries.min(7)).min(LONGEST_PAUSE);
        self.again.push(Again { job, at: Instant::now() + pause, tries: tries.saturating_add(1) });
    }

    fn run_again(&mut self, batch: &mut Batch, now: Instant) {
        let (due, rest) = std::mem::take(&mut self.again).into_iter().partition(|again: &Again| again.at <= now);
        self.again = rest;
        for again in due {
            if batch.broken.is_some() || batch.count >= MOST {
                self.again.push(again);
            } else {
                self.run_sure(again.job, again.tries, batch);
            }
        }
    }

    /// Renews the lease inside this batch. When the commit fails it is simply due again a moment later.
    fn run_beat(&mut self, batch: &mut Batch, now: Instant) {
        let Some(beat) = self.beat.as_mut().filter(|beat| beat.at <= now) else { return };
        beat.at = now + leases::RENEW;
        batch.has_beat = true;
        let about = beat.about.clone();
        self.tx.start();
        if let Err(error) = leases::beat(&self.tx, &about) {
            tracing::error!(%error, "the lease could not be renewed, it will be tried again");
            if let Some(beat) = &mut self.beat {
                beat.at = now + LONGEST_PAUSE;
            }
            if self.tx.is_autocommit() {
                batch.broken = Some(error);
            }
        }
    }

    fn first_beat(&mut self, about: About) -> Result<(), StoreError> {
        self.alone(|tx| leases::beat(tx, &about))?;
        self.beat = Some(Beat { about, at: Instant::now() + leases::RENEW });
        Ok(())
    }

    /// A transaction with one closure of the store itself.
    fn alone(&self, act: impl FnOnce(&Tx) -> Result<(), StoreError>) -> Result<(), StoreError> {
        self.tx.run("BEGIN IMMEDIATE")?;
        self.tx.start();
        let result = act(&self.tx).and_then(|()| self.tx.run("COMMIT"));
        if result.is_err() && !self.tx.is_autocommit() {
            self.tx.run("ROLLBACK")?;
        }
        result
    }

    fn checkpoint(&self) -> Result<bool, StoreError> {
        let mut statement = self.tx.prepare("PRAGMA wal_checkpoint(TRUNCATE)")?;
        let is_busy: i64 = statement.query_row((), |r| r.get(0))?;
        Ok(is_busy == 0)
    }

    /// The write lock was not free for five seconds, or the file cannot be used. Everybody who waits is told; what must
    /// be stored stays.
    fn could_not_begin(&mut self, first: Option<Job>, error: &StoreError) {
        tracing::error!(%error, "a write transaction could not begin");
        let mut other = None;
        let mut next = first;
        for _ in 0..MOST {
            let Some(job) = next.take().or_else(|| self.waiting()) else { break };
            other = self.turn_away(job, error);
            if other.is_some() {
                break;
            }
        }
        let soon = Instant::now() + FIRST_PAUSE;
        for again in &mut self.again {
            again.at = again.at.max(soon);
        }
        if let Some(beat) = &mut self.beat {
            beat.at = beat.at.max(soon);
        }
        if other.is_some() {
            self.batch(other);
        }
    }
}

#[cfg(test)]
mod tests;

enum Next {
    /// A job, or only something that is due.
    Work(Option<Job>),
    End,
}
