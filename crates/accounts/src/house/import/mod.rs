//! Accounts and keys from the old gateway, once (accounts.md 12).
//!
//! `blance-server import --from <file> --rate <rupiah per dollar> [--commit]`. Without `--commit` everything is done in a
//! transaction that is taken back, so the report says exactly what would happen. Customers change nothing: their keys and
//! passwords stay valid. At the end three sums must match, or nothing is changed.
//!
//! The old file holds every key in clear text. Encrypt or destroy it and its copies afterwards.

mod old;
mod write;

use std::path::{Path, PathBuf};

use blance_store::StoreError;
use serde::Serialize;

use crate::Accounts;

/// What the command was asked to do.
#[derive(Clone, Debug)]
pub struct ImportWish {
    /// The database file of the old gateway. It is opened for reading only.
    pub from: PathBuf,
    /// The database of its payment service, to warn about payments that wait. Nothing is taken from it.
    pub billing: Option<PathBuf>,
    /// Whole rupiah for one dollar, as the old gateway counted.
    pub rate: i64,
    pub commit: bool,
}

/// A number on both sides. They must be the same.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Sum {
    pub old: i64,
    pub new: i64,
}

impl Sum {
    /// Whether nothing was lost or added.
    pub const fn fits(&self) -> bool {
        self.old == self.new
    }
}

/// What was done, or would be done.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Report {
    pub committed: bool,
    pub accounts: Sum,
    /// Keys that are not deleted.
    pub keys: Sum,
    /// Micro-rupiah.
    pub balance: Sum,
    /// Providers taken over. All are switched off.
    pub providers: u32,
    /// One sentence for everything that is not simply copied.
    pub remarks: Vec<String>,
}

/// Why nothing was imported.
#[derive(Clone, Debug, thiserror::Error)]
pub enum ImportError {
    #[error("There is no database at {0}.")]
    Missing(String),
    /// A copy without its journal would lack the last changes.
    #[error(
        "The old gateway has not written everything into its file yet: {0} is not empty. Stop the old gateway first; then run `sqlite3 <file> 'PRAGMA wal_checkpoint(TRUNCATE)'`."
    )]
    Unwritten(String),
    #[error("This is not the database of the old gateway: {0}.")]
    Unreadable(String),
    #[error("The rate is whole rupiah for one dollar, from 1.000 to 100.000.")]
    Rate,
    #[error("The old gateway was imported before. A second import would double every balance.")]
    Again,
    #[error("These user names would be the same: {0}. Rename them in the old gateway first.")]
    SameNames(String),
    #[error("These keys are the same: {0}. Delete one of them in the old gateway first.")]
    SameKeys(String),
    #[error("The sums do not match ({0}). Nothing was changed.")]
    Sums(String),
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl From<rusqlite::Error> for ImportError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Store(error.into())
    }
}

/// One old unit in micro-rupiah: a dollar was 500 000 units.
const fn unit(rate: i64) -> i64 {
    rate * 2
}

impl Accounts {
    /// Runs the import or tries it.
    pub async fn import_old(&self, wish: ImportWish) -> Result<Report, ImportError> {
        if !(1_000..=100_000).contains(&wish.rate) {
            return Err(ImportError::Rate);
        }
        let (from, billing) = (wish.from.clone(), wish.billing.clone());
        let old = tokio::task::spawn_blocking(move || old::read(&from, billing.as_deref()));
        let old = old.await.map_err(|_| ImportError::Unreadable("reading it ended unexpectedly".to_owned()))??;
        let loopback = self.house.config.loopback_providers;
        self.store()
            .write(move |tx| {
                let mut report = write::all(tx, &old, unit(wish.rate), loopback)?;
                for (name, sum) in [("accounts", report.accounts), ("keys", report.keys), ("balance", report.balance)] {
                    if !sum.fits() {
                        let what = format!("{name}: {} in the old gateway, {} here", sum.old, sum.new);
                        return Err(Stop::Failed(ImportError::Sums(what)));
                    }
                }
                report.committed = wish.commit;
                if !wish.commit {
                    // An error takes everything back, and carries the report out.
                    return Err(Stop::Tried(Box::new(report)));
                }
                write::remember(tx, &report)?;
                Ok(report)
            })
            .await
            .or_else(|stop| match stop {
                Stop::Tried(report) => Ok(*report),
                Stop::Failed(error) => Err(error),
            })
    }
}

/// How the transaction of a try ends.
enum Stop {
    Tried(Box<Report>),
    Failed(ImportError),
}

impl From<ImportError> for Stop {
    fn from(error: ImportError) -> Self {
        Self::Failed(error)
    }
}

impl From<StoreError> for Stop {
    fn from(error: StoreError) -> Self {
        Self::Failed(error.into())
    }
}

/// The journal beside a database file.
fn journal_of(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push("-wal");
    name.into()
}
