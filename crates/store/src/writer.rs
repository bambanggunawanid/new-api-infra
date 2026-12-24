use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use tokio::sync::{OwnedSemaphorePermit, watch};

use crate::conn::ended_early;
use crate::connect::BUSY;
use crate::journal::{self, Closed};
use crate::leases::{self, About};
use crate::queue::{Alert, Answer, Job, Once, Sure, guarded};
use crate::trouble::{Trouble, tell};
use crate::{StoreError, Tx, signals};

/// Closures in one commit, at most.
const MOST: usize = 256;
/// A batch that has been collecting for this long is committed, so that its first caller and the other server do not
/// wait for the slowest closure behind it.
const LONGEST: Duration = Duration::from_millis(20);
/// The gap after a commit while another server is alive: SQLite does not queue its writers, so without a gap the one
/// that commits back to back keeps the other one waiting.
const GAP: Duration = Duration::from_millis(1);
/// Without another server there is still such a gap after so much work without a pause. A command on the host has no lease
/// and cannot be seen, and the emergency stop is needed when the load is highest.
const WITHOUT_GAP: Duration = Duration::from_millis(20);
/// How often a writer that waits for the lock tries again: several times in one gap of the other. SQLite's own waiting
/// sleeps up to 100 ms and would miss nearly every gap.
const TRY_AGAIN: Duration = Duration::from_micros(300);
/// How long the writer waits for each reader in the way of an empty log. It holds the write lock meanwhile, so nobody
/// anywhere can reserve or settle.
const READERS: Duration = Duration::from_millis(10);
/// Callers that are turned away at once when there is no transaction for them: everybody in the queue, and as many again
/// who waited in front of it.
const MOST_TURNED_AWAY: usize = 2_048;
/// Rows that the journal has are deleted together with the next work, at the latest after this time.
const TIDY: Duration = Duration::from_millis(100);
/// How long something that is not urgent waits for others to share their commit with it.
const WHENEVER: Duration = Duration::from_millis(50);
/// How long settlements are still tried when every handle was dropped without [`Store::close`](crate::Store::close).
const ORPHANED: Duration = Duration::from_secs(20);
/// Pauses before a settlement, or the lease, is tried again.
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
    /// What is not urgent and waits for a commit, oldest first.
    whenever: Vec<(Box<dyn Once>, Option<OwnedSemaphorePermit>)>,
    /// When it gets a commit of its own.
    whenever_at: Instant,
    beat: Option<Beat>,
    /// Commits that fail one after the other.
    trouble: Trouble,
    /// The same for the journal of closed things.
    journal_trouble: Trouble,
    /// Lines that the journal has and whose rows are still there.
    handed: Vec<i64>,
    /// When these rows go.
    tidy_at: Instant,
    /// How long it waits for the write lock.
    lock_wait: Duration,
    /// How long a batch collects.
    longest: Duration,
    /// The last moment at which others could get the lock.
    rested: Instant,
    /// Set by a store that closes: until when settlements are still tried.
    stop: Option<Instant>,
    /// Told at the very end: how many settlements could not be stored.
    ended: watch::Sender<Option<usize>>,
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
    /// How often in a row it could not be stored.
    tries: u32,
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
    /// So many rows of the journal were deleted in it.
    tidied: usize,
}

impl Writer {
    pub fn new(tx: Tx, jobs: Receiver<Job>, length: Arc<AtomicUsize>, ended: watch::Sender<Option<usize>>) -> Self {
        let now = Instant::now();
        Self {
            tx,
            jobs,
            length,
            again: Vec::new(),
            whenever: Vec::new(),
            whenever_at: now,
            beat: None,
            trouble: Trouble::default(),
            journal_trouble: Trouble::default(),
            handed: Vec::new(),
            tidy_at: now,
            lock_wait: BUSY,
            longest: LONGEST,
            rested: now,
            stop: None,
            ended,
            orphaned: None,
        }
    }

    /// Runs until the store is closed and everything queued is answered.
    pub fn run(mut self) {
        while let Next::Work(job) = self.next() {
            self.batch(job);
        }
        let unsettled = self.again.iter().filter(|again| again.job.is_settlement()).count();
        for again in self.again.drain(..).filter(|again| !again.job.is_settlement()) {
            tracing::warn!(what = again.job.describe(), "given up, because the store closes");
        }
        let leave = |tx: &Tx| {
            journal::remove(tx, &self.handed)?;
            if self.beat.is_some() { leases::leave(tx) } else { Ok(()) }
        };
        if (self.beat.is_some() || !self.handed.is_empty())
            && let Err(error) = self.alone(leave)
        {
            tracing::warn!(%error, "the lease could not be removed, it will run out by itself");
        }
        // The last connection to leave moves the log into the database file.
        if let Err((_, error)) = self.tx.into_conn().into_inner().close() {
            tracing::warn!(%error, "the database did not close cleanly, nothing is lost");
        }
        self.ended.send_replace(Some(unsettled));
    }

    /// Waits for something to do.
    fn next(&mut self) -> Next {
        loop {
            let now = Instant::now();
            if self.is_due(now) {
                return Next::Work(None);
            }
            let job = if let Some(until) = &self.stop {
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
                    Ok(job) => {
                        let got = Instant::now();
                        if got.saturating_duration_since(now) >= GAP {
                            self.rested = got;
                        }
                        job
                    }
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
        self.beat.as_ref().is_some_and(|beat| beat.at <= now)
            || self.again.iter().any(|again| again.at <= now)
            || self.is_untidy(now)
            || (!self.whenever.is_empty()
                && (self.whenever_at <= now || self.stop.is_some() || self.orphaned.is_some()))
    }

    fn is_untidy(&self, now: Instant) -> bool {
        !self.handed.is_empty() && self.tidy_at <= now
    }

    fn patience(&self, now: Instant) -> Duration {
        let beat = self.beat.iter().map(|beat| beat.at);
        let tidy = (!self.handed.is_empty()).then_some(self.tidy_at);
        let whenever = (!self.whenever.is_empty()).then_some(self.whenever_at);
        let next = self.again.iter().map(|again| again.at).chain(beat).chain(tidy).chain(whenever).min();
        next.map_or(Duration::from_secs(3_600), |at| at.saturating_duration_since(now))
    }

    /// One transaction with everything that waits.
    fn batch(&mut self, first: Option<Job>) {
        // These run on their own: they are not a change, or end the loop.
        let first = match first {
            Some(Job::Stop { until }) => {
                self.stop.get_or_insert(until);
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
            Some(Job::Lines { until }) => {
                self.hand_over_left(until);
                return;
            }
            Some(Job::Whenever(once, permit)) if self.length.load(Ordering::Relaxed) == 0 => {
                if self.whenever.is_empty() {
                    self.whenever_at = Instant::now() + WHENEVER;
                }
                self.whenever.push((once, permit));
                return;
            }
            other => other,
        };
        if let Err(error) = self.begin() {
            self.could_not_begin(first, &error);
            return;
        }
        let started = Instant::now();
        let mut batch = Batch::default();
        self.run_beat(&mut batch, started);
        self.run_again(&mut batch, started);
        self.run_whenever(&mut batch);
        self.run_tidy(&mut batch, started);
        let mut later = None;
        let mut next = first.or_else(|| if batch.broken.is_none() { self.waiting() } else { None });
        while let Some(job) = next.take() {
            if let Some(error) = &batch.broken {
                // The lease or a repeated settlement took the transaction with it before this job had its turn.
                later = self.turn_away(job, &error.clone());
                break;
            }
            match job {
                Job::Once(once, permit) | Job::Whenever(once, permit) => {
                    drop(permit);
                    self.run_once(once, &mut batch);
                }
                Job::Sure(sure) => self.run_sure(sure, 0, &mut batch),
                other => {
                    later = Some(other);
                    break;
                }
            }
            if batch.count >= MOST || batch.broken.is_some() || started.elapsed() >= self.longest {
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
            Job::Once(once, _) | Job::Whenever(once, _) => {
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

    /// Waits for the write lock and begins a transaction: at once, or in the next gap that another writer leaves.
    fn begin(&self) -> Result<(), StoreError> {
        let until = Instant::now() + self.lock_wait;
        // SQLite must not wait by itself here.
        self.tx.busy_timeout(Duration::ZERO)?;
        let result = loop {
            match self.tx.run("BEGIN IMMEDIATE") {
                Err(StoreError::Busy) if Instant::now() < until => std::thread::sleep(TRY_AGAIN),
                result => break result,
            }
        };
        let restored = self.tx.busy_timeout(BUSY);
        result?;
        Ok(restored?)
    }

    fn commit(&self, count: usize) -> Result<(), StoreError> {
        let started = Instant::now();
        self.tx.expect_events();
        self.tx.commit()?;
        metrics::histogram!("db_commit_seconds").record(started.elapsed().as_secs_f64());
        metrics::histogram!("db_ops_per_commit").record(count as f64);
        Ok(())
    }

    /// Nothing went out before this line. Now everybody hears what came of the commit.
    fn finish(&mut self, result: &Result<(), StoreError>, batch: Batch) {
        match result {
            Ok(()) => {
                self.has_worked(batch.has_beat);
                self.handed.drain(..batch.tidied);
                self.publish();
            }
            Err(error) => {
                self.has_failed("a commit failed, everything in it was taken back", error, batch.count);
                if !self.tx.is_autocommit()
                    && let Err(error) = self.tx.run("ROLLBACK")
                {
                    tracing::error!(%error, "and the transaction could not be ended");
                }
                self.tx.shared().bus.expected(&self.tx.take_after().expected);
                self.tx.drop_unsettled_vault();
                if batch.tidied > 0 {
                    self.tidy_at = Instant::now() + LONGEST_PAUSE;
                }
                if batch.has_beat
                    && let Some(beat) = &mut self.beat
                {
                    beat.at = Instant::now() + pause_after(beat.tries);
                    beat.tries = beat.tries.saturating_add(1);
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
        if self.tx.shared().others.load(Ordering::Relaxed) || self.rested.elapsed() >= WITHOUT_GAP {
            std::thread::sleep(GAP);
            self.rested = Instant::now();
        }
    }

    fn has_failed(&mut self, what: &str, error: &StoreError, closures: usize) {
        tell(self.trouble.failed(Instant::now()), what, error, closures);
        self.tx.shared().is_failing.store(true, Ordering::Relaxed);
    }

    fn has_worked(&mut self, has_beat: bool) {
        if has_beat && let Some(beat) = &mut self.beat {
            beat.tries = 0;
        }
        if let Some(times) = self.trouble.worked(Instant::now()) {
            tracing::info!(times, "the database can store again");
        }
        self.tx.shared().is_failing.store(self.trouble.lasts(), Ordering::Relaxed);
    }

    /// What follows a commit, in this order: snapshots, so that whoever is answered already sees them; the journal, so
    /// that nothing closed is reported before it is written down; events.
    fn publish(&mut self) {
        // A closure that found new data keys kept them to itself. Now that nothing can be taken back, everybody gets them.
        let has_new_keys = self.tx.drop_unsettled_vault();
        if (self.tx.take_changed() || has_new_keys)
            && let Err(error) = self.tx.shared().refresh(&self.tx)
        {
            tracing::error!(%error, "the snapshots could not be renewed");
        }
        let after = self.tx.take_after();
        self.hand_over(after.closed);
        let shared = self.tx.shared();
        if self.tx.take_signalled()
            && let Ok(newest) = signals::newest(&self.tx)
        {
            shared.announce(newest);
        }
        for (user, event) in after.events {
            shared.bus.emit(user, event);
        }
        shared.bus.expected(&after.expected);
    }

    /// Gives lines to the journal. Their rows go only when it has them. A process without a journal, for example a command
    /// on the host, leaves them to the next server.
    fn hand_over(&mut self, lines: Vec<(i64, Closed)>) {
        if lines.is_empty() {
            return;
        }
        let (rows, lines): (Vec<i64>, Vec<Closed>) = lines.into_iter().unzip();
        let Some(hook) = self.tx.shared().hook.get() else { return };
        match guarded(|| hook(&lines)).unwrap_or_else(|| Err("it panicked".to_owned())) {
            Ok(()) => {
                if let Some(times) = self.journal_trouble.worked(Instant::now()) {
                    tracing::info!(times, "the journal of closed things can be written again");
                }
                if self.handed.is_empty() {
                    self.tidy_at = Instant::now() + TIDY;
                }
                self.handed.extend(rows);
            }
            Err(error) => {
                let say = self.journal_trouble.failed(Instant::now());
                tell(say, "the journal of closed things was not written", &StoreError::Io(error.clone()), lines.len());
                let day = self.tx.shared().clock.now().get() / 86_400_000;
                let what = format!(
                    "The journal of closed keys and accounts cannot be written: {error}. After a restore, what was \
                     closed since then would be open again. It is tried again every second."
                );
                self.put_back(Box::new(Alert { dedupe: format!("journal:{day}"), what }), 0);
            }
        }
    }

    /// Lines up to this row that are still there although their own process should have handed them over.
    fn hand_over_left(&mut self, until: i64) {
        let mut after = 0;
        loop {
            let mut lines = match journal::waiting(&self.tx, after, until) {
                Ok(lines) => lines,
                Err(error) => {
                    tracing::warn!(%error, "the lines for the journal could not be read");
                    return;
                }
            };
            let Some((last, _)) = lines.last() else { return };
            after = *last;
            // These are only waiting to be deleted.
            lines.retain(|(row, _)| !self.handed.contains(row));
            self.hand_over(lines);
        }
    }

    fn run_once(&self, once: Box<dyn crate::queue::Once>, batch: &mut Batch) {
        batch.count += 1;
        let (started, origin) = (Instant::now(), once.origin());
        let mark = self.tx.mark();
        self.tx.start();
        if let Err(error) = self.tx.savepoint("SAVEPOINT closure") {
            guarded(|| once.refuse(error.clone()));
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
        let result = match self.tx.savepoint("SAVEPOINT closure") {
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
            return Some(ended_early());
        }
        let failure = self.tx.failure();
        if keep {
            if failure.is_some() {
                return failure;
            }
        } else {
            self.tx.forget_since(mark);
            if let Err(error) = self.tx.run("ROLLBACK TO closure") {
                return Some(error);
            }
        }
        if let Err(error) = self.tx.run("RELEASE closure") {
            return Some(error);
        }
        self.tx.write_alerts();
        // The alert itself can be what the disk had no room for.
        self.tx.is_autocommit().then(ended_early)
    }

    fn put_back(&mut self, job: Box<dyn Sure>, tries: u32) {
        self.again.push(Again { job, at: Instant::now() + pause_after(tries), tries: tries.saturating_add(1) });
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

    /// What was not urgent has found a commit.
    fn run_whenever(&mut self, batch: &mut Batch) {
        for (once, permit) in std::mem::take(&mut self.whenever) {
            drop(permit);
            match batch.broken.clone() {
                Some(error) => _ = guarded(|| once.refuse(error)),
                None => self.run_once(once, batch),
            }
        }
    }

    /// Deletes the rows of lines that the journal has.
    fn run_tidy(&mut self, batch: &mut Batch, now: Instant) {
        if batch.broken.is_some() || !self.is_untidy(now) {
            return;
        }
        let rows = &self.handed[..self.handed.len().min(MOST)];
        match self.tx.attempt(|tx| journal::remove(tx, rows)) {
            Ok(Ok(())) => batch.tidied = rows.len(),
            Ok(Err(error)) => {
                tracing::warn!(%error, "rows of the journal could not be deleted");
                self.tidy_at = now + LONGEST_PAUSE;
            }
            Err(error) => batch.broken = Some(error),
        }
    }

    /// Renews the lease inside this batch. When the commit fails it is due again after a pause that grows.
    fn run_beat(&mut self, batch: &mut Batch, now: Instant) {
        let Some(beat) = self.beat.as_mut().filter(|beat| beat.at <= now) else { return };
        beat.at = now + leases::RENEW;
        let about = beat.about.clone();
        self.tx.start();
        let renewed = leases::beat(&self.tx, &about);
        batch.has_beat = renewed.is_ok();
        if let Err(error) = renewed {
            if let Some(beat) = &mut self.beat {
                beat.at = now + LONGEST_PAUSE;
            }
            if self.tx.is_autocommit() {
                batch.broken = Some(error);
            } else {
                self.has_failed("the lease could not be renewed, it will be tried again", &error, 0);
            }
        }
    }

    fn first_beat(&mut self, about: About) -> Result<(), StoreError> {
        self.alone(|tx| leases::beat(tx, &about))?;
        self.beat = Some(Beat { about, at: Instant::now() + leases::RENEW, tries: 0 });
        Ok(())
    }

    /// A transaction with one closure of the store itself.
    fn alone(&self, act: impl FnOnce(&Tx) -> Result<(), StoreError>) -> Result<(), StoreError> {
        self.begin()?;
        self.tx.start();
        let result = act(&self.tx).and_then(|()| self.tx.commit());
        if result.is_err() && !self.tx.is_autocommit() {
            self.tx.run("ROLLBACK")?;
        }
        result
    }

    /// Moves the log into the database file and empties it. `false`: a reader is in the way, or another writer.
    fn checkpoint(&self) -> Result<bool, StoreError> {
        let run = |mode: &str| -> Result<(i64, i64, i64), StoreError> {
            let mut statement = self.tx.prepare(&format!("PRAGMA wal_checkpoint({mode})"))?;
            Ok(statement.query_row((), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?)
        };
        // This part needs no lock that anybody waits for. A reader that holds an older moment shows here already.
        let (_, pages, moved) = run("PASSIVE")?;
        if moved < pages {
            return Ok(false);
        }
        self.tx.busy_timeout(READERS)?;
        let emptied = run("TRUNCATE");
        self.tx.busy_timeout(BUSY)?;
        Ok(emptied?.0 == 0)
    }

    /// The write lock was not free for five seconds, or the file cannot be used. Everybody who waits is told; what must
    /// be stored stays.
    fn could_not_begin(&mut self, first: Option<Job>, error: &StoreError) {
        self.has_failed("a write transaction could not begin", error, 0);
        for (once, _) in std::mem::take(&mut self.whenever) {
            guarded(|| once.refuse(error.clone()));
        }
        let mut other = None;
        let mut next = first;
        for _ in 0..MOST_TURNED_AWAY {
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
            beat.at = beat.at.max(Instant::now() + pause_after(beat.tries));
            beat.tries = beat.tries.saturating_add(1);
        }
        self.tidy_at = self.tidy_at.max(soon);
        if other.is_some() {
            self.batch(other);
        }
    }
}

/// How long something waits that has failed so many times before.
fn pause_after(tries: u32) -> Duration {
    FIRST_PAUSE.saturating_mul(1 << tries.min(7)).min(LONGEST_PAUSE)
}

#[cfg(test)]
mod tests;

enum Next {
    /// A job, or only something that is due.
    Work(Option<Job>),
    End,
}
