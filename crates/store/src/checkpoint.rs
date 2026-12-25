//! Empties the log beside the database file.
//!
//! SQLite moves the pages of the log into the file by itself, but it can begin the log anew only when nobody reads. So
//! reads are held back for a moment while the writer tries.

use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::Duration;

use crate::StoreError;
use crate::queue::{Job, Queue};
use crate::shared::Shared;

/// How long running reads have to end. Reads of pages take a few milliseconds.
const READERS: Duration = Duration::from_millis(100);
/// How long new reads wait for the writer at most.
const WRITER: Duration = Duration::from_millis(300);

/// What came of it. `Late` when the writer is busy with something else; it does the work as soon as it can.
pub(crate) enum Emptied {
    Now(Result<bool, StoreError>),
    Late(Receiver<Result<bool, StoreError>>),
}

/// Asks the writer to empty the log while no read of this process is under way. Blocks for less than half a second.
pub(crate) fn empty_the_log(shared: &Shared, queue: &Queue) -> Emptied {
    shared.gate.while_shut(READERS, |_| {
        let (answer, result) = channel();
        if queue.send(Job::Checkpoint(answer)).is_err() {
            return Emptied::Now(Err(StoreError::Closed));
        }
        match result.recv_timeout(WRITER) {
            Ok(result) => Emptied::Now(result),
            Err(RecvTimeoutError::Timeout) => Emptied::Late(result),
            Err(RecvTimeoutError::Disconnected) => Emptied::Now(Err(StoreError::Closed)),
        }
    })
}
