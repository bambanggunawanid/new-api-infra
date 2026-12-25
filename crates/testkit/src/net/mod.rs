//! The HTTP server under every stand-in, and what it remembers.

mod call;
mod chunks;
mod fault;
mod gate;
mod port;
mod server;
mod tls;

pub use call::{Call, End};
pub use chunks::Chunks;
pub(crate) use chunks::Slicer;
pub use fault::Fault;
pub(crate) use fault::{Faults, Plain, json_answer, leave_first, text_answer};
pub use gate::Gate;
pub use port::{Port, free_port};
pub(crate) use server::{Lost, Options, Reply};
pub use server::{Server, serve};
pub use tls::TestCa;
pub(crate) use tls::Tls;

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// How long the helpers that wait for a stand-in give it before they end the test.
pub(crate) const PATIENCE: Duration = Duration::from_secs(10);

/// Locks, also after another test thread has panicked while it held the lock.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// An HTTP client for tests: no proxy from the environment, no redirects, trusts the certificates of the stand-ins.
pub fn plain_client() -> reqwest::Client {
    let ca = reqwest::Certificate::from_der(TestCa::shared().der()).expect("the test certificate is valid");
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .tls_certs_only([ca])
        .build()
        .expect("static client options")
}
