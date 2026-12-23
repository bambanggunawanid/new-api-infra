use std::sync::{Mutex, MutexGuard, PoisonError};

/// Takes a lock also after a panic in another holder. Everything behind our locks is whole between two statements, so
/// there is nothing to protect anybody from, and one failed request must not stop all others.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
