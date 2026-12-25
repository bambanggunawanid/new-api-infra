//! Catches the measurements of the store, to see how closures were put into batches.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use metrics::{Counter, Gauge, Histogram, HistogramFn, Key, KeyName, Metadata, Recorder, SharedString, Unit};

#[derive(Clone, Default)]
pub struct Recorded(Arc<Mutex<HashMap<String, Arc<Series>>>>);

#[derive(Default)]
pub struct Series(Mutex<Vec<f64>>);

impl HistogramFn for Series {
    fn record(&self, value: f64) {
        self.0.lock().unwrap().push(value);
    }
}

impl Recorded {
    /// Once per process: every test has its own.
    pub fn install() -> Self {
        let recorded = Self::default();
        assert!(metrics::set_global_recorder(recorded.clone()).is_ok());
        recorded
    }

    pub fn take(&self, name: &str) -> Vec<f64> {
        let series = self.0.lock().unwrap().get(name).cloned();
        series.map(|s| std::mem::take(&mut *s.0.lock().unwrap())).unwrap_or_default()
    }
}

impl Recorder for Recorded {
    fn describe_counter(&self, _: KeyName, _: Option<Unit>, _: SharedString) {}
    fn describe_gauge(&self, _: KeyName, _: Option<Unit>, _: SharedString) {}
    fn describe_histogram(&self, _: KeyName, _: Option<Unit>, _: SharedString) {}

    fn register_counter(&self, _: &Key, _: &Metadata<'_>) -> Counter {
        Counter::noop()
    }

    fn register_gauge(&self, _: &Key, _: &Metadata<'_>) -> Gauge {
        Gauge::noop()
    }

    fn register_histogram(&self, key: &Key, _: &Metadata<'_>) -> Histogram {
        let series = self.0.lock().unwrap().entry(key.name().to_owned()).or_default().clone();
        Histogram::from_arc(series)
    }
}
