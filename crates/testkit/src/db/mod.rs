//! A real database in a temporary folder, with a clock that stands still until the test moves it.

mod large;
mod play;
mod sample;
mod seed;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use blance_common::TestClock;
use blance_store::{Conn, Options, Store, StoreError, Tx, ledger, new_instance};
use blance_vault::{Master, Masters};
use rusqlite::types::FromSql;
use tempfile::TempDir;

pub use large::Large;
pub use play::{NewRefusals, Played};
pub use sample::Sample;
pub use seed::{Buyer, NewCustomer, NewModel, NewOrder, NewProvider, Staff, TestKey, TestModel, TestProvider};

/// A database of its own for one test. Several can run in one process; everything disappears with the last clone.
#[derive(Clone)]
pub struct TestDb {
    pub store: Store,
    /// Everything reads the time from here. It starts at 14:00 in Jakarta on Wednesday, 23 December 2026.
    pub clock: TestClock,
    path: PathBuf,
    folder: Arc<TempDir>,
}

impl TestDb {
    /// An empty database.
    #[must_use]
    pub fn new() -> Self {
        // In memory where that is possible: these tests are about rules, not about the disk.
        let memory = Path::new("/dev/shm");
        Self::open_in(if memory.is_dir() { tempfile::tempdir_in(memory) } else { tempfile::tempdir() })
    }

    /// The same in the system's folder for temporary files, for measurements: on a real disk every commit waits until it is
    /// written, as in production.
    #[must_use]
    pub fn on_disk() -> Self {
        Self::open_in(tempfile::tempdir())
    }

    fn open_in(folder: std::io::Result<TempDir>) -> Self {
        let folder = Arc::new(folder.expect("a temporary folder"));
        let path = folder.path().join("blance.db");
        let clock = TestClock::default();
        let store = Store::open(&path, options(&clock)).expect("a new database opens");
        Self { store, clock, path, folder }
    }

    /// Another server on the same file and with the same clock, as during a deploy.
    #[must_use]
    pub fn second(&self) -> Self {
        self.second_with(Self::masters()).expect("the database opens a second time")
    }

    /// The same with other master keys. An error when they do not fit.
    pub fn second_with(&self, masters: Masters) -> Result<Self, StoreError> {
        let store = Store::open(&self.path, Options { masters, ..options(&self.clock) })?;
        Ok(Self { store, ..self.clone() })
    }

    /// The database file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// A folder that lives as long as the database.
    pub fn folder(&self) -> &Path {
        self.folder.path()
    }

    /// The master key of every test database.
    pub fn masters() -> Masters {
        Masters::new(Master::new(1, [1; 32]), Vec::new())
    }

    /// Changes something, and ends the test when that fails.
    #[track_caller]
    pub fn write<T: Send + 'static>(
        &self,
        change: impl FnOnce(&Tx) -> Result<T, StoreError> + Send + 'static,
    ) -> impl Future<Output = T> {
        let (from, result) = (std::panic::Location::caller(), self.store.write(change));
        async move { result.await.unwrap_or_else(|error| panic!("{from}: {error}")) }
    }

    /// Asks something, and ends the test when that fails.
    #[track_caller]
    pub fn read<T: Send + 'static>(
        &self,
        question: impl FnOnce(&Conn) -> Result<T, StoreError> + Send + 'static,
    ) -> impl Future<Output = T> {
        let (from, result) = (std::panic::Location::caller(), self.store.read(question));
        async move { result.await.unwrap_or_else(|error| panic!("{from}: {error}")) }
    }

    /// The first column of the first row.
    #[track_caller]
    pub fn one<T: FromSql + Send + 'static>(&self, sql: impl Into<String>) -> impl Future<Output = T> {
        let sql = sql.into();
        self.read(move |c| Ok(c.query_row(&sql, (), |r| r.get(0))?))
    }

    /// Runs one statement and says how many rows it changed. Not for money: that goes through the ledger.
    #[track_caller]
    pub fn sql(&self, sql: impl Into<String>) -> impl Future<Output = usize> {
        let sql = sql.into();
        self.write(move |tx| Ok(tx.execute(&sql, ())?))
    }

    /// Every invariant of the ledger holds.
    pub async fn is_sound(&self) {
        let violations = self.read(ledger::check).await;
        assert!(violations.is_empty(), "{violations:#?}");
    }
}

impl Default for TestDb {
    fn default() -> Self {
        Self::new()
    }
}

fn options(clock: &TestClock) -> Options {
    Options { masters: TestDb::masters(), clock: Arc::new(clock.clone()), instance: new_instance() }
}
