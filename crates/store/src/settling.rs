//! From the reservation to the settlement: what is reserved is always settled.
//!
//! A request takes a [`Slot`] when it is admitted, and gives it up when its settlement has committed. The slot is its place
//! in the settle queue, so handing over the final numbers never waits and never fails. The settlement is then repeated
//! until its commit has returned, and [`Store::close`](crate::Store::close) waits for it.

use std::ops::Deref;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use tokio::sync::{OwnedSemaphorePermit, oneshot};

use crate::ledger::{self, Admission, Ending, Refusal, Reserve, Reserved, Settle, Settled};
use crate::queue::{Done, Job, Once, Queue, Sure, guarded};
use crate::{StoreError, Tx};

/// A place in the settle queue. Take it with [`Store::slot`](crate::Store::slot) before anything else is done for a
/// request; dropping it gives it back.
pub struct Slot {
    queue: Arc<Queue>,
    _place: OwnedSemaphorePermit,
}

impl Slot {
    pub(crate) fn take(queue: &Arc<Queue>) -> Option<Self> {
        Some(Self { _place: queue.slot()?, queue: queue.clone() })
    }

    /// Hands a settlement over. For a request that was reserved with [`Store::reserve`](crate::Store::reserve) use
    /// [`Running::settle`].
    pub fn settle(self, settle: Settle) -> Settling {
        let (answer, settled) = oneshot::channel();
        self.queue.is_settling(settle.request);
        let queue = self.queue.clone();
        let work = Work { settle, slot: self, answer: Some(answer), result: None };
        // An error gives the work back, because the store was closed while a request still ran. Dropping it is noted.
        drop(queue.send(Job::Sure(Box::new(work))));
        Settling(settled)
    }
}

impl std::fmt::Debug for Slot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Slot")
    }
}

/// Comes true when the settlement has committed. Whoever does not want to know drops it; the settlement goes on.
#[derive(Debug)]
pub struct Settling(oneshot::Receiver<Settled>);

impl Future for Settling {
    /// `None`: the store was closed before it could be stored.
    type Output = Option<Settled>;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.0).poll(context).map(Result::ok)
    }
}

/// A settlement on its way.
struct Work {
    settle: Settle,
    slot: Slot,
    /// Taken when the settlement has committed.
    answer: Option<oneshot::Sender<Settled>>,
    result: Option<Settled>,
}

impl Sure for Work {
    fn run(&mut self, tx: &Tx) -> Result<(), StoreError> {
        self.result = match ledger::settle(tx, &self.settle) {
            Ok(settled) => Some(settled),
            // There never was such a request, and trying again will not make one.
            Err(StoreError::NotFound(_)) => {
                tracing::error!(what = self.describe(), "nothing to settle");
                None
            }
            Err(error) => return Err(error),
        };
        Ok(())
    }

    fn committed(mut self: Box<Self>) {
        self.slot.queue.has_settled(self.settle.request);
        if let (Some(answer), Some(settled)) = (self.answer.take(), self.result) {
            let _ = answer.send(settled);
        }
    }

    fn describe(&self) -> String {
        let Settle { request, ending, usage, .. } = &self.settle;
        format!("settlement of request row {}, {ending:?}, {usage:?}", request.0)
    }

    fn is_settlement(&self) -> bool {
        true
    }
}

impl Drop for Work {
    /// Only a store that closes gives a settlement up. The hold stays and the next server releases it as lost, free of
    /// charge; what was used is then only in this line.
    fn drop(&mut self) {
        if self.answer.is_some() {
            tracing::error!(what = self.describe(), "a request was not settled, because the store has closed");
        }
    }
}

/// What [`Store::reserve`](crate::Store::reserve) answers.
#[derive(Debug)]
pub enum Admitted {
    /// Send it, and settle it whatever happens.
    Running(Running),
    Refused(Refusal),
}

/// A request that holds credit. It cannot be forgotten: when it is dropped without a settlement, for example because the
/// customer went away while the reservation was being written, it is closed as `left` with a cost of 0.
///
/// Once the provider was called, always end it with [`Running::settle`]: only the caller knows what was used.
#[derive(Debug)]
pub struct Running {
    reserved: Reserved,
    slot: Option<Slot>,
}

impl Running {
    /// Hands over the final numbers, without waiting. Do this before the last bytes of the answer go out, so that the
    /// customer's next request always comes after it.
    pub fn settle(mut self, settle: Settle) -> Settling {
        match self.slot.take() {
            Some(slot) => slot.settle(Settle { request: self.reserved.request, ..settle }),
            None => Settling(oneshot::channel().1),
        }
    }
}

impl Deref for Running {
    type Target = Reserved;

    fn deref(&self) -> &Reserved {
        &self.reserved
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(slot) = self.slot.take() {
            drop(slot.settle(Settle::new(self.reserved.request, Ending::Left)));
        }
    }
}

/// The reservation as a job. It differs from an ordinary closure in one point: when the caller has gone away in the
/// meantime, the hold is not left behind.
pub(crate) struct Admit {
    pub reserve: Reserve,
    pub slot: Slot,
    pub answer: oneshot::Sender<Result<Admitted, StoreError>>,
}

impl Once for Admit {
    fn run(self: Box<Self>, tx: &Tx) -> Done {
        let Self { reserve, slot, answer } = *self;
        let result = guarded(|| ledger::reserve(tx, &reserve)).unwrap_or(Err(StoreError::Panicked));
        Done {
            keep: result.is_ok(),
            answer: Box::new(move |commit| {
                // Only now there is a hold: a slot that is armed earlier could settle a request that never existed.
                let admitted = commit.and(result).map(|admission| match admission {
                    Admission::Reserved(reserved) => Admitted::Running(Running { reserved, slot: Some(slot) }),
                    Admission::Refused(refusal) => Admitted::Refused(refusal),
                });
                // Nobody there: what comes back is dropped here, and that settles it.
                let _ = answer.send(admitted);
            }),
        }
    }

    fn refuse(self: Box<Self>, error: StoreError) {
        let _ = self.answer.send(Err(error));
    }
}
