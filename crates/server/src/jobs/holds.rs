use std::time::Duration;

use blance_common::{Job, Schedule};
use blance_store::Store;

/// Credit that a dead server had reserved goes back to its customers, free of charge (10-money.md 3.3).
pub(super) fn release(store: &Store) -> Job {
    let store = store.clone();
    Job::active("holds", Schedule::Every(Duration::from_secs(10)), move |_| {
        let store = store.clone();
        async move {
            let released = store.release_lost().await.map_err(|error| error.to_string())?;
            if released > 0 {
                tracing::warn!(released, "requests of a server that died were closed, free of charge");
            }
            Ok(())
        }
    })
}
