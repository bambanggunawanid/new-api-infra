use std::cell::{Cell, RefCell};
use std::ops::Deref;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use blance_common::{Ms, Secret, UserId};
use blance_shapes::Live;
use blance_vault::{Purpose, Vault, VaultError};
use rusqlite::Connection;
use rusqlite::functions::FunctionFlags;

use crate::catalogue::Catalogue;
use crate::journal::{self, Closed, ClosedKind};
use crate::settings::Settings;
use crate::shared::Shared;
use crate::{StoreError, outbox};

/// An open database: one consistent moment of it, for reading.
///
/// It dereferences to the connection of `rusqlite`. Use `prepare_cached` for every statement that runs more than once.
pub struct Conn {
    c: Connection,
    shared: Arc<Shared>,
    now: Cell<Ms>,
    /// Only the writer has this: a key ring that it has read inside the open transaction. It is for this transaction
    /// alone, because its rows may never be committed.
    unsettled_vault: Option<RefCell<Option<Arc<Vault>>>>,
}

impl Conn {
    pub(crate) fn new(c: Connection, shared: Arc<Shared>) -> Self {
        let now = Cell::new(shared.clock.now());
        Self { c, shared, now, unsettled_vault: None }
    }

    /// The time at which the closure began. It does not move while the closure runs, so all its rows agree.
    pub fn now(&self) -> Ms {
        self.now.get()
    }

    /// The random name of this process.
    pub fn instance(&self) -> &str {
        &self.shared.instance
    }

    /// The key ring, for hashes and for sealing.
    pub fn vault(&self) -> Arc<Vault> {
        self.shared.vault.load_full()
    }

    /// Seals a value to its place. Take the place from [`places`](crate::places).
    pub fn seal(&self, purpose: Purpose, place: &str, plain: &[u8]) -> Result<Vec<u8>, StoreError> {
        Ok(self.shared.vault.load().seal(purpose, place, plain)?)
    }

    /// Opens a sealed value. When another server has made a new data key in the meantime, the keys are loaded again.
    pub fn open_sealed(&self, purpose: Purpose, place: &str, blob: &[u8]) -> Result<Secret<Vec<u8>>, StoreError> {
        let vault = self.vault();
        match vault.open_value(purpose, place, blob) {
            Err(VaultError::UnknownKey(id)) => match self.newer_vault(&vault)? {
                Some(vault) => Ok(vault.open_value(purpose, place, blob)?),
                None => Err(VaultError::UnknownKey(id).into()),
            },
            opened => Ok(opened?),
        }
    }

    /// [`Conn::open_sealed`] for text.
    pub fn open_sealed_text(&self, purpose: Purpose, place: &str, blob: &[u8]) -> Result<Secret<String>, StoreError> {
        let bytes = self.open_sealed(purpose, place, blob)?;
        let text = std::str::from_utf8(bytes.expose()).map_err(|_| StoreError::Vault(VaultError::Format))?;
        Ok(Secret::new(text.to_owned()))
    }

    /// A key ring with data keys that `than` does not have, because another server has just made them. The table is read
    /// for this at most once a second. Ask after a lookup by hash found nothing, and look again when there is an answer.
    pub fn newer_vault(&self, than: &Arc<Vault>) -> Result<Option<Arc<Vault>>, StoreError> {
        let Some(unsettled) = &self.unsettled_vault else {
            return self.shared.newer_vault(&self.c, than, true);
        };
        // What this transaction sees may be taken back. Others get it when it has committed, and not before: whatever was
        // sealed with a data key that never came to be could never be opened again.
        if let Some(vault) = &*unsettled.borrow() {
            return Ok((!Arc::ptr_eq(vault, than)).then(|| vault.clone()));
        }
        let newer = self.shared.newer_vault(&self.c, than, false)?;
        if let Some(vault) = &newer {
            unsettled.replace(Some(vault.clone()));
        }
        Ok(newer)
    }

    /// Forgets the key ring of the open transaction. `true`: there was one.
    pub(crate) fn drop_unsettled_vault(&self) -> bool {
        let had = self.unsettled_vault.as_ref().is_some_and(|vault| vault.take().is_some());
        if had {
            self.shared.ask_for_keys_again();
        }
        had
    }

    /// Models, prices, providers and switches as they were at most a second ago. Switches in it are for pages:
    /// a request asks [`switches::standing`](crate::switches::standing).
    pub fn catalogue(&self) -> Arc<Catalogue> {
        self.shared.catalogue.load_full()
    }

    /// The operators' settings as they were at most a second ago.
    pub fn settings(&self) -> Arc<Settings> {
        self.shared.settings.load_full()
    }

    /// Whether anybody listens to this customer's events here. Saves the work of describing what nobody hears.
    pub fn is_listened(&self, user: UserId) -> bool {
        self.shared.bus.is_wanted(user)
    }

    pub(crate) fn start(&self) {
        self.now.set(self.shared.clock.now());
    }

    pub(crate) fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    pub(crate) fn into_inner(self) -> Connection {
        self.c
    }
}

impl Deref for Conn {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        &self.c
    }
}

/// An open write transaction. Everything a [`Conn`] can do, and what follows the commit.
///
/// Nothing leaves before the commit: events, journal lines and answers of a closure that fails, or whose commit fails,
/// are dropped with its changes.
pub struct Tx {
    conn: Conn,
    after: RefCell<After>,
    touched: Touched,
    /// The writer is committing. At any other time a commit is refused.
    may_commit: Arc<AtomicBool>,
}

/// What a batch does once it is safe.
#[derive(Default)]
pub(crate) struct After {
    pub events: Vec<(UserId, Live)>,
    /// Whose events the bus was told to expect.
    pub expected: Vec<UserId>,
    /// Lines for the journal, with their row numbers in `journal_lines`.
    pub closed: Vec<(i64, Closed)>,
    /// A line for the journal could not be written down.
    failed: Option<StoreError>,
    /// These survive the failure of their closure.
    alerts: Vec<(String, String)>,
}

/// How much was waiting when a closure began.
#[derive(Clone, Copy)]
pub(crate) struct Mark {
    events: usize,
    closed: usize,
}

impl Tx {
    pub(crate) fn new(mut conn: Conn) -> Result<Self, StoreError> {
        let touched = Touched::watch(&conn)?;
        conn.unsettled_vault = Some(RefCell::default());
        // A full disk or a failed read makes SQLite end the transaction by itself. Whatever a closure does after that
        // would be a transaction of its own and stored at once, although its caller is told that everything failed. So
        // SQLite asks here before every commit, and turns one that the writer did not order into a rollback.
        let may_commit = Arc::new(AtomicBool::new(false));
        let is_ordered = may_commit.clone();
        conn.c.commit_hook(Some(move || !is_ordered.load(Ordering::Relaxed)))?;
        Ok(Self { conn, after: RefCell::default(), touched, may_commit })
    }

    /// Ends the transaction: everything in it is on the disk when this returns.
    pub(crate) fn commit(&self) -> Result<(), StoreError> {
        self.may_commit.store(true, Ordering::Relaxed);
        let result = self.run("COMMIT");
        self.may_commit.store(false, Ordering::Relaxed);
        result
    }

    /// Opens a savepoint. An error when there is no transaction any more: the savepoint would begin a new one.
    pub(crate) fn savepoint(&self, sql: &str) -> Result<(), StoreError> {
        if self.is_autocommit() {
            return Err(ended_early());
        }
        self.run(sql)
    }

    /// Tells everybody who listens to this customer, after the commit.
    pub fn emit(&self, user: UserId, event: Live) {
        if self.is_listened(user) {
            self.after.borrow_mut().events.push((user, event));
        }
    }

    /// Writes a line into the journal after the commit: this key, account, operator, code or switch must stay closed
    /// even when an older copy of the database comes back.
    ///
    /// The line stands in the database until the journal has it, so it also gets there when this process dies in between.
    pub fn closed(&self, kind: ClosedKind, id: impl Into<String>) {
        let closed = Closed { at: self.now(), kind, id: id.into() };
        let written = journal::write(self, &closed);
        let mut after = self.after.borrow_mut();
        match written {
            Ok(row) => after.closed.push((row, closed)),
            // Nothing may be closed without its line: the whole transaction ends with this error.
            Err(error) => after.failed = Some(error),
        }
    }

    /// Why a closure must not be kept although it did not fail.
    pub(crate) fn failure(&self) -> Option<StoreError> {
        self.after.borrow_mut().failed.take()
    }

    /// Tells the operators about something that should not happen, once per `dedupe` text. The notice is written even
    /// when the closure fails afterwards.
    pub fn alert(&self, dedupe: impl Into<String>, what: impl Into<String>) {
        let what = what.into();
        tracing::error!(what, "something that should not happen");
        self.after.borrow_mut().alerts.push((dedupe.into(), what));
    }

    /// Runs a part that may fail without ending the whole closure: its changes are taken back, the rest stays.
    pub fn attempt<T, E>(&self, part: impl FnOnce(&Self) -> Result<T, E>) -> Result<Result<T, E>, StoreError> {
        let mark = self.mark();
        self.savepoint("SAVEPOINT part")?;
        let result = part(self);
        if result.is_err() {
            self.run("ROLLBACK TO part")?;
            self.forget_since(mark);
        }
        self.run("RELEASE part")?;
        Ok(result)
    }

    pub(crate) fn run(&self, sql: &str) -> Result<(), StoreError> {
        self.prepare_cached(sql)?.execute(())?;
        Ok(())
    }

    pub(crate) fn mark(&self) -> Mark {
        let after = self.after.borrow();
        Mark { events: after.events.len(), closed: after.closed.len() }
    }

    pub(crate) fn forget_since(&self, mark: Mark) {
        self.drop_unsettled_vault();
        let mut after = self.after.borrow_mut();
        after.events.truncate(mark.events);
        after.closed.truncate(mark.closed);
    }

    /// Writes the alerts of the closure that has just ended, one way or the other. An alert that cannot be written is only
    /// logged; but it can take the whole transaction with it, so look afterwards.
    pub(crate) fn write_alerts(&self) {
        let alerts = std::mem::take(&mut self.after.borrow_mut().alerts);
        for (dedupe, what) in alerts {
            if self.is_autocommit() {
                return;
            }
            let notice = blance_shapes::Notice::Oddity { what };
            let written = self.attempt(|tx| outbox::push(tx, outbox::To::Operators, &notice, &dedupe));
            if let Err(error) | Ok(Err(error)) = written {
                tracing::error!(%error, "an alert could not be written");
            }
        }
    }

    /// Tells the bus whose events follow the commit that comes now.
    pub(crate) fn expect_events(&self) {
        let mut after = self.after.borrow_mut();
        self.shared().bus.expect(&after.events);
        after.expected = after.events.iter().map(|(user, _)| *user).collect();
    }

    pub(crate) fn take_after(&self) -> After {
        std::mem::take(&mut *self.after.borrow_mut())
    }

    /// Whether a row behind the snapshots was written since the last call.
    pub(crate) fn take_changed(&self) -> bool {
        self.touched.snapshot.swap(false, Ordering::Relaxed)
    }

    /// Whether a signal was written since the last call.
    pub(crate) fn take_signalled(&self) -> bool {
        self.touched.signals.swap(false, Ordering::Relaxed)
    }

    pub(crate) fn into_conn(self) -> Conn {
        self.conn
    }
}

/// The transaction is gone, with everything that was done in it.
pub(crate) fn ended_early() -> StoreError {
    StoreError::Io("the transaction ended before its time".to_owned())
}

/// Notices which tables this connection writes.
///
/// Any crate may write settings, prices or switches with its own SQL, and they must be in force here at once. So the
/// connection itself watches these tables: temporary triggers, which only it has, raise a flag. The hook that SQLite
/// offers for this is silent for tables without row numbers, and `switches` is one.
struct Touched {
    snapshot: Arc<AtomicBool>,
    signals: Arc<AtomicBool>,
}

const SNAPSHOT_TABLES: [&str; 8] =
    ["settings", "data_keys", "models", "prices", "routes", "providers", "provider_keys", "switches"];

impl Touched {
    fn watch(c: &Connection) -> Result<Self, StoreError> {
        let touched = Self { snapshot: Arc::default(), signals: Arc::default() };
        for (name, flag) in [("snapshot_touched", &touched.snapshot), ("signals_touched", &touched.signals)] {
            let flag = flag.clone();
            c.create_scalar_function(name, 0, FunctionFlags::SQLITE_UTF8, move |_| {
                flag.store(true, Ordering::Relaxed);
                Ok(0i64)
            })?;
        }
        for table in SNAPSHOT_TABLES {
            for change in ["INSERT", "UPDATE", "DELETE"] {
                c.execute_batch(&format!(
                    "CREATE TEMP TRIGGER touched_{table}_{change} AFTER {change} ON main.{table}
                     BEGIN SELECT snapshot_touched(); END"
                ))?;
            }
        }
        c.execute_batch(
            "CREATE TEMP TRIGGER touched_signals AFTER INSERT ON main.signals BEGIN SELECT signals_touched(); END",
        )?;
        Ok(touched)
    }
}

impl Deref for Tx {
    type Target = Conn;

    fn deref(&self) -> &Conn {
        &self.conn
    }
}
