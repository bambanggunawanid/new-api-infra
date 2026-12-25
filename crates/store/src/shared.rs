use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use arc_swap::ArcSwap;
use blance_common::SharedClock;
use blance_vault::{DataKey, Masters, Vault};
use rusqlite::Connection;
use tokio::sync::watch;

use crate::catalogue::{self, Catalogue};
use crate::gate::Gate;
use crate::journal::Closed;
use crate::leases::Liveness;
use crate::live::Bus;
use crate::lock::lock;
use crate::refusals::Refusals;
use crate::settings::{self, Settings};
use crate::{StoreError, ring};

/// Receives what was closed, after the commit and before anybody is told. An error is why the lines are not in the journal.
pub(crate) type ClosedHook = Box<dyn Fn(&[Closed]) -> Result<(), String> + Send + Sync>;

/// What the writer, the readers, the watcher and the handle have in common.
pub(crate) struct Shared {
    pub path: PathBuf,
    pub instance: String,
    pub clock: SharedClock,
    pub masters: Masters,
    pub vault: ArcSwap<Vault>,
    pub settings: ArcSwap<Settings>,
    pub catalogue: ArcSwap<Catalogue>,
    pub bus: Arc<Bus>,
    pub refusals: Refusals,
    pub liveness: Mutex<Liveness>,
    /// Another server may be writing: the writer leaves it a gap after every commit.
    pub others: AtomicBool,
    /// This server runs the jobs, as far as was known a moment ago.
    pub active: AtomicBool,
    /// Commits failed until a moment ago.
    pub is_failing: AtomicBool,
    /// The number of the newest signal, to wake its readers.
    pub signals: watch::Sender<i64>,
    pub hook: OnceLock<ClosedHook>,
    /// Holds reads back while the log is emptied.
    pub gate: Gate,
    /// Somebody asked for an empty log and a reader was in the way: the watcher tries again.
    pub wants_checkpoint: AtomicBool,
    loaded: Mutex<Loaded>,
    asked: Mutex<Option<Instant>>,
}

/// What the snapshots were made from.
struct Loaded {
    keys: Vec<DataKey>,
    settings: u64,
    catalogue: u64,
}

const SETTINGS: &[&str] = &["SELECT key, value FROM settings ORDER BY key"];
/// An unknown data key makes us look again at most this often.
const ASK_AGAIN: Duration = Duration::from_secs(1);

impl Shared {
    /// Loads everything once. The vault must open: a server without its keys must not start.
    pub fn new(
        c: &Connection,
        path: PathBuf,
        instance: String,
        clock: SharedClock,
        masters: Masters,
    ) -> Result<Self, StoreError> {
        let keys = ring::rows(c)?;
        let vault = Vault::open(&keys, &masters)?;
        let settings = Settings::load(c)?;
        let catalogue = Catalogue::load(c, &vault)?;
        let loaded = Loaded {
            keys,
            settings: settings::fingerprint(c, SETTINGS)?,
            catalogue: settings::fingerprint(c, catalogue::WATCHED)?,
        };
        Ok(Self {
            path,
            instance,
            clock,
            masters,
            vault: ArcSwap::from_pointee(vault),
            settings: ArcSwap::from_pointee(settings),
            catalogue: ArcSwap::from_pointee(catalogue),
            bus: Bus::new(),
            refusals: Refusals::default(),
            liveness: Mutex::default(),
            others: AtomicBool::new(false),
            active: AtomicBool::new(false),
            is_failing: AtomicBool::new(false),
            signals: watch::Sender::new(0),
            hook: OnceLock::new(),
            gate: Gate::default(),
            wants_checkpoint: AtomicBool::new(false),
            loaded: Mutex::new(loaded),
            asked: Mutex::default(),
        })
    }

    /// Wakes whoever waits for signals when there is a newer one.
    pub fn announce(&self, newest: i64) {
        self.signals.send_if_modified(|last| {
            let is_news = newest > *last;
            *last = newest.max(*last);
            is_news
        });
    }

    /// The size of the log beside the database file.
    pub fn wal_bytes(&self) -> u64 {
        let mut wal = self.path.clone().into_os_string();
        wal.push("-wal");
        std::fs::metadata(wal).map_or(0, |file| file.len())
    }

    /// Makes the snapshots new when their rows have changed. Unchanged ones keep their `Arc`.
    ///
    /// Two threads call this: the writer after its own changes and the watcher for those of others. The lock makes them
    /// take turns, and each begins to read only when it has the lock, so an older state never replaces a newer one.
    pub fn refresh(&self, c: &Connection) -> Result<(), StoreError> {
        let mut loaded = lock(&self.loaded);
        let moment = c.unchecked_transaction()?;
        let keys = ring::rows(&moment)?;
        let mut new_keys = keys != loaded.keys;
        if new_keys {
            match Vault::open(&keys, &self.masters) {
                Ok(vault) => {
                    self.vault.store(Arc::new(vault));
                    loaded.keys = keys;
                }
                // Another server has changed the master key. This one goes on with the keys it has.
                Err(error) => {
                    new_keys = false;
                    tracing::error!(%error, "the new data keys do not open here");
                }
            }
        }
        let print = settings::fingerprint(&moment, SETTINGS)?;
        if print != loaded.settings {
            self.settings.store(Arc::new(Settings::load(&moment)?));
            loaded.settings = print;
        }
        let print = settings::fingerprint(&moment, catalogue::WATCHED)?;
        if new_keys || print != loaded.catalogue {
            self.catalogue.store(Arc::new(Catalogue::load(&moment, &self.vault.load())?));
            loaded.catalogue = print;
        }
        Ok(())
    }

    /// Looks for data keys that `than` does not have, made by another server a moment ago. `None`: there are none.
    ///
    /// `for_all`: everybody uses them from now on. Never say so inside a write transaction, which may still be taken back.
    pub fn newer_vault(
        &self,
        c: &Connection,
        than: &Arc<Vault>,
        for_all: bool,
    ) -> Result<Option<Arc<Vault>>, StoreError> {
        let current = self.vault.load_full();
        if !Arc::ptr_eq(&current, than) {
            return Ok(Some(current));
        }
        let now = Instant::now();
        {
            let mut asked = lock(&self.asked);
            if asked.is_some_and(|last| now.saturating_duration_since(last) < ASK_AGAIN) {
                return Ok(None);
            }
            *asked = Some(now);
        }
        let mut loaded = lock(&self.loaded);
        let keys = ring::rows(c)?;
        // The caller may look at an older moment of the database than we have loaded: only a higher number is news.
        let newest = |keys: &[DataKey]| keys.iter().map(|key| key.id).max();
        if newest(&keys) <= newest(&loaded.keys) {
            return Ok(None);
        }
        let vault = Arc::new(Vault::open(&keys, &self.masters)?);
        if for_all {
            self.vault.store(vault.clone());
            loaded.keys = keys;
        }
        Ok(Some(vault))
    }

    /// The next question for new data keys is answered at once.
    pub fn ask_for_keys_again(&self) {
        *lock(&self.asked) = None;
    }
}
