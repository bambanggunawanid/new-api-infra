use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, Location, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Instant;

use blance_common::RequestId;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};

use crate::leases::About;
use crate::lock::lock;
use crate::{StoreError, Tx};

/// Closures that may wait for the writer. Whoever comes later waits before queueing.
const ROOM: usize = 1_024;
/// Requests that may run or wait for their settlement. The relay admits at most 4 096 at once.
pub(crate) const SLOTS: usize = 8_192;

/// What a closure left behind: whether its changes stay, and the answer that goes out after the commit.
pub(crate) struct Done {
    pub keep: bool,
    pub answer: Answer,
}

/// Tells the caller. It is given the result of the commit.
pub(crate) type Answer = Box<dyn FnOnce(Result<(), StoreError>) + Send>;

/// A closure that runs once and that somebody waits for.
pub(crate) trait Once: Send {
    /// The line of code that asked for it, for the log.
    fn origin(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn run(self: Box<Self>, tx: &Tx) -> Done;
    /// The transaction could not even begin.
    fn refuse(self: Box<Self>, error: StoreError);
}

/// Work that must reach the database: it is repeated until its commit has returned.
pub(crate) trait Sure: Send {
    fn run(&mut self, tx: &Tx) -> Result<(), StoreError>;
    fn committed(self: Box<Self>);
    /// For the log, when the store has to close without it.
    fn describe(&self) -> String;
    /// Whether it is about money. Only these are counted when the store has to close without them.
    fn is_settlement(&self) -> bool {
        false
    }
}

/// Something that the operators must hear about, noticed outside of any closure.
pub(crate) struct Alert {
    pub dedupe: String,
    pub what: String,
}

impl Sure for Alert {
    fn run(&mut self, tx: &Tx) -> Result<(), StoreError> {
        tx.alert(self.dedupe.clone(), self.what.clone());
        Ok(())
    }

    fn committed(self: Box<Self>) {}

    fn describe(&self) -> String {
        format!("an alert: {}", self.what)
    }
}

pub(crate) enum Job {
    /// The permit is given back when the closure begins.
    Once(Box<dyn Once>, Option<OwnedSemaphorePermit>),
    /// The same for something that is not urgent: it goes with the next commit that is made anyway.
    Whenever(Box<dyn Once>, Option<OwnedSemaphorePermit>),
    Sure(Box<dyn Sure>),
    /// Renew the row of this server from now on.
    Beat(About, oneshot::Sender<Result<(), StoreError>>),
    /// Move everything from the log into the database file and empty the log. `false`: somebody is in the way.
    Checkpoint(mpsc::Sender<Result<bool, StoreError>>),
    /// Hand the lines up to this row to the journal: nobody else has done it.
    Lines {
        until: i64,
    },
    /// Do what is queued, then end. Settlements that cannot be stored are given up at `until`.
    Stop {
        until: Instant,
    },
}

/// The way to the writer. First in, first out: a settlement that is queued before the last bytes of an answer go out is
/// always ahead of the customer's next request.
pub(crate) struct Queue {
    jobs: mpsc::Sender<Job>,
    room: Arc<Semaphore>,
    slots: Arc<Semaphore>,
    /// Jobs that wait, for the measurements.
    length: Arc<AtomicUsize>,
    is_closing: AtomicBool,
    /// Requests whose settlement was handed over and has not committed yet.
    unsettled: Mutex<HashSet<RequestId>>,
}

impl Queue {
    pub fn new(length: Arc<AtomicUsize>) -> (Self, mpsc::Receiver<Job>) {
        let (jobs, receiver) = mpsc::channel();
        let queue = Self {
            jobs,
            room: Arc::new(Semaphore::new(ROOM)),
            slots: Arc::new(Semaphore::new(SLOTS)),
            length,
            is_closing: AtomicBool::new(false),
            unsettled: Mutex::default(),
        };
        (queue, receiver)
    }

    /// Queues a job without asking for room. An error gives the job back: the writer has ended.
    pub fn send(&self, job: Job) -> Result<(), Job> {
        self.length.fetch_add(1, Ordering::Relaxed);
        self.jobs.send(job).map_err(|mpsc::SendError(job)| {
            self.length.fetch_sub(1, Ordering::Relaxed);
            job
        })
    }

    /// Queues a closure, after waiting for room.
    pub async fn call(&self, once: Box<dyn Once>) -> Result<(), StoreError> {
        self.queue(once, Job::Once).await
    }

    /// The same for something that is not urgent.
    pub async fn call_whenever(&self, once: Box<dyn Once>) -> Result<(), StoreError> {
        self.queue(once, Job::Whenever).await
    }

    async fn queue(
        &self,
        once: Box<dyn Once>,
        job: impl FnOnce(Box<dyn Once>, Option<OwnedSemaphorePermit>) -> Job,
    ) -> Result<(), StoreError> {
        if self.is_closing.load(Ordering::Acquire) {
            return Err(StoreError::Closed);
        }
        let permit = self.room.clone().acquire_owned().await.map_err(|_| StoreError::Closed)?;
        self.send(job(once, Some(permit))).map_err(|_| StoreError::Closed)
    }

    /// A place for one settlement. `None`: all are taken.
    pub fn slot(&self) -> Option<OwnedSemaphorePermit> {
        if self.is_closing.load(Ordering::Acquire) {
            return None;
        }
        self.slots.clone().try_acquire_owned().ok()
    }

    /// From now on only settlements are taken. `true` for the first caller.
    pub fn close(&self) -> bool {
        self.room.close();
        !self.is_closing.swap(true, Ordering::AcqRel)
    }

    pub fn unsettled(&self) -> HashSet<RequestId> {
        lock(&self.unsettled).clone()
    }

    pub fn is_settling(&self, request: RequestId) {
        lock(&self.unsettled).insert(request);
    }

    pub fn has_settled(&self, request: RequestId) {
        lock(&self.unsettled).remove(&request);
    }

    pub fn length(&self) -> usize {
        self.length.load(Ordering::Relaxed)
    }
}

/// An ordinary closure of [`Store::write`](crate::Store::write).
pub(crate) struct Call<F, T, E> {
    pub from: &'static Location<'static>,
    pub closure: F,
    pub answer: oneshot::Sender<Result<T, E>>,
}

impl<F, T, E> Once for Call<F, T, E>
where
    F: FnOnce(&Tx) -> Result<T, E> + Send,
    T: Send + 'static,
    E: From<StoreError> + Send + 'static,
{
    fn origin(&self) -> Option<&'static Location<'static>> {
        Some(self.from)
    }

    fn run(self: Box<Self>, tx: &Tx) -> Done {
        let Self { closure, answer, .. } = *self;
        let result = guarded(|| closure(tx)).unwrap_or_else(|| Err(StoreError::Panicked.into()));
        Done {
            keep: result.is_ok(),
            answer: Box::new(move |commit| {
                // When the commit failed, nothing this closure has seen or decided ever happened: also its own error may
                // rest on a neighbour's change that is gone now.
                let result = match commit {
                    Ok(()) => result,
                    Err(error) => Err(error.into()),
                };
                // Nobody waits any more when the caller has gone away.
                let _ = answer.send(result);
            }),
        }
    }

    fn refuse(self: Box<Self>, error: StoreError) {
        let _ = self.answer.send(Err(error.into()));
    }
}

/// Runs something that may panic. `None`: it did. The message goes to the panic hook, not to us.
pub(crate) fn guarded<T>(act: impl FnOnce() -> T) -> Option<T> {
    // What a closure can leave half done inside the database is taken back with its savepoint, and nothing else is shared.
    catch_unwind(AssertUnwindSafe(act)).ok()
}
