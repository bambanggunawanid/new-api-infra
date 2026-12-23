//! `/metrics` for the operators' door (80-server.md 6). The crates count while they work; here the numbers become text.

use blance_store::Store;
use metrics_exporter_prometheus::{BuildError, Matcher, PrometheusBuilder, PrometheusHandle};

use crate::memory;

/// Seconds: from a tenth of a millisecond, which is a good commit, to ten minutes, which is a long answer.
const SECONDS: &[f64] = &[
    0.0001, 0.00025, 0.0005, 0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 15.0, 60.0, 600.0,
];
const PER_COMMIT: &[f64] = &[1.0, 2.0, 4.0, 8.0, 16.0, 32.0, 64.0, 128.0, 256.0];

/// All numbers of this process.
#[derive(Clone)]
pub struct Numbers {
    handle: PrometheusHandle,
    store: Store,
}

/// Begins to count. A second call in one process gets a handle that stays empty; only tests do that.
pub fn count() -> Result<PrometheusHandle, BuildError> {
    let recorder = PrometheusBuilder::new()
        .set_buckets_for_metric(Matcher::Suffix("_seconds".to_owned()), SECONDS)?
        .set_buckets_for_metric(Matcher::Full("db_ops_per_commit".to_owned()), PER_COMMIT)?
        .build_recorder();
    let handle = recorder.handle();
    let _ = metrics::set_global_recorder(recorder);
    Ok(handle)
}

impl Numbers {
    pub const fn new(handle: PrometheusHandle, store: Store) -> Self {
        Self { handle, store }
    }

    /// The text for `/metrics`, with the present state of the process.
    pub fn text(&self) -> String {
        let small =
            |bytes: Option<u64>| bytes.map(|bytes| f64::from(u32::try_from(bytes / 1024).unwrap_or(u32::MAX)) * 1024.0);
        if let Some(bytes) = small(memory::live_bytes()) {
            metrics::gauge!("heap_live_bytes").set(bytes);
        }
        if let Some(bytes) = small(memory::resident_bytes()) {
            metrics::gauge!("process_resident_bytes").set(bytes);
        }
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let tasks = runtime.metrics().num_alive_tasks();
            metrics::gauge!("tokio_alive_tasks").set(f64::from(u32::try_from(tasks).unwrap_or(u32::MAX)));
        }
        let waiting = self.store.unsettled();
        metrics::gauge!("settlements_waiting").set(f64::from(u32::try_from(waiting).unwrap_or(u32::MAX)));
        metrics::gauge!("live_streams")
            .set(f64::from(u32::try_from(self.store.live().listeners()).unwrap_or(u32::MAX)));
        self.handle.render()
    }

    /// Without this, times that nobody asks for would pile up.
    pub fn tidy(&self) {
        self.handle.run_upkeep();
    }
}
