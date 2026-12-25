use std::collections::HashSet;
use std::panic::Location;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use blance_common::{Id, Ms, Req, RequestId, SharedClock, UserId, random_base62};
use blance_vault::{Masters, Vault};
use rusqlite::Connection;
use tokio::sync::{oneshot, watch};

use crate::catalogue::Catalogue;
use crate::checkpoint::{Emptied, empty_the_log};
use crate::compare::Known;
use crate::connect::{BUSY, Role, connect, create, prepare};
use crate::facts::{self, Facts};
use crate::journal::{Closed, Written};
use crate::leases::{self, About, Lease};
use crate::ledger::{self, Reserve};
use crate::live::{Bus, Listener};
use crate::lock::lock;
use crate::migrate::{self, Need};
use crate::queue::{Call, Job, Queue};
use crate::readers::{self, Readers};
use crate::settings::Settings;
use crate::settling::{Admit, Admitted, Slot};
use crate::shared::Shared;
use crate::signals::Signals;
use crate::watch::{Flush, StopSign, Watcher};
use crate::writer::Writer;
use crate::{Conn, StoreError, Tx, backup, ring};

/// How long [`Store::close`] tries to store settlements that fail.
const LAST_TRIES: Duration = Duration::from_secs(20);

/// What a store needs to know.
#[derive(Clone)]
pub struct Options {
    /// The master keys: the active one first, then older ones that are still needed.
    pub masters: Masters,
    pub clock: SharedClock,
    /// The random name of this process, new at every start: [`new_instance`].
    pub instance: String,
}

/// A name for this process: 16 random characters. Never the name of its slot: after a crash the next process in the same
/// slot must not pass for the dead one, or the holds of the dead one would never be released.
pub fn new_instance() -> String {
    random_base62(16)
}

/// The database. Cheap to clone; all clones are one store.
#[derive(Clone)]
pub struct Store {
    inner: Arc<Inner>,
}

struct Inner {
    shared: Arc<Shared>,
    queue: Arc<Queue>,
    readers: Arc<Readers>,
    stop: Arc<StopSign>,
    watcher: Mutex<Option<JoinHandle<()>>>,
    /// The result of closing, once somebody has closed it.
    /// The writer's last word: how many settlements could not be stored.
    ended: watch::Receiver<Option<usize>>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.stop.raise();
    }
}

impl Store {
    /// Opens the database of a server: makes it when there is none, brings it up to date and creates the first data keys.
    ///
    /// A master key that does not fit, or a database that needs a newer program, is refused before anything is changed.
    /// This call blocks for a moment; make it before the listeners open.
    pub fn open(path: impl AsRef<Path>, options: Options) -> Result<Self, StoreError> {
        let path = path.as_ref();
        if std::fs::metadata(path).map_or(0, |file| file.len()) == 0 {
            create(path)?;
        }
        Self::start(path, options, true)
    }

    /// Opens the database for a command on the host. It never makes or upgrades one: that is for `serve` and `migrate`.
    pub fn open_existing(path: impl AsRef<Path>, options: Options) -> Result<Self, StoreError> {
        let path = path.as_ref();
        if std::fs::metadata(path).map_or(0, |file| file.len()) == 0 {
            return Err(StoreError::Missing(path.display().to_string()));
        }
        Self::start(path, options, false)
    }

    /// Looks at a database without changing it: does the master key fit, can this program work with it. Returns the
    /// versions of the steps that [`Store::open`] would take first.
    pub fn preview(path: impl AsRef<Path>, masters: &Masters) -> Result<Vec<i64>, StoreError> {
        let path = path.as_ref();
        if std::fs::metadata(path).map_or(0, |file| file.len()) == 0 {
            return Err(StoreError::Missing(path.display().to_string()));
        }
        let c = connect(path, Role::Reader)?;
        let waiting = migrate::waiting(&c)?;
        let keys = if waiting.contains(&1) { Vec::new() } else { ring::rows(&c)? };
        if !keys.is_empty() {
            Vault::open(&keys, masters)?;
        }
        Ok(waiting)
    }

    fn start(path: &Path, options: Options, may_upgrade: bool) -> Result<Self, StoreError> {
        let Options { masters, clock, instance } = options;
        let is_name = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
        if instance.is_empty() || instance.len() > 64 || !instance.chars().all(is_name) {
            return Err(StoreError::Refused("the name of an instance has 1 to 64 letters, digits, - and _"));
        }
        // Two servers that start together on a new file get in each other's way while both prepare it, and then SQLite
        // does not wait but answers at once. Everything in this step can be done again.
        let until = Instant::now() + BUSY;
        let c = loop {
            match ready(path, &masters, clock.now(), may_upgrade) {
                Err(StoreError::Busy) if Instant::now() < until => std::thread::sleep(Duration::from_millis(5)),
                result => break result?,
            }
        };

        let shared = Arc::new(Shared::new(&c, path.to_owned(), instance, clock, masters)?);
        let tx = Tx::new(Conn::new(c, shared.clone()))?;
        let length = Arc::default();
        let (queue, jobs) = Queue::new(Arc::clone(&length));
        let queue = Arc::new(queue);
        let (say, ended) = watch::channel(None);
        let writer = Writer::new(tx, jobs, length, say);
        let stop = Arc::new(StopSign::default());
        let conn = readers::open(&shared)?;
        let watcher = Watcher::new(shared.clone(), conn, Arc::downgrade(&queue), stop.clone());
        std::thread::Builder::new().name("db-writer".to_owned()).spawn(move || writer.run())?;
        let watcher = std::thread::Builder::new().name("db-watcher".to_owned()).spawn(move || watcher.run())?;
        Ok(Self {
            inner: Arc::new(Inner {
                readers: Arc::new(Readers::new(shared.clone())),
                shared,
                queue,
                stop,
                watcher: Mutex::new(Some(watcher)),
                ended,
            }),
        })
    }

    /// Changes something. The closure runs on the writer thread inside a transaction; the answer comes when its commit is
    /// on the disk.
    ///
    /// An error or a panic takes back what this closure did and nothing else. Do everything that belongs together in one
    /// call, and nothing slow: everybody else waits. A call that is dropped before it began changes nothing; after that
    /// the closure runs to its end, whether somebody still waits or not.
    #[track_caller]
    pub fn write<F, T, E>(&self, closure: F) -> impl Future<Output = Result<T, E>> + Send + use<F, T, E>
    where
        F: FnOnce(&Tx) -> Result<T, E> + Send + 'static,
        T: Send + 'static,
        E: From<StoreError> + Send + 'static,
    {
        let (queue, from) = (self.inner.queue.clone(), Location::caller());
        async move {
            let (answer, result) = oneshot::channel();
            queue.call(Box::new(Call { closure, answer, from })).await?;
            result.await.unwrap_or_else(|_| Err(StoreError::Closed.into()))
        }
    }

    /// The same for something that is not urgent: it goes with the next commit that somebody waits for, and gets one of its
    /// own only when there is none within a twentieth of a second. A commit waits for the disk, and everybody waits for it.
    #[track_caller]
    pub fn write_whenever<F, T, E>(&self, closure: F) -> impl Future<Output = Result<T, E>> + Send + use<F, T, E>
    where
        F: FnOnce(&Tx) -> Result<T, E> + Send + 'static,
        T: Send + 'static,
        E: From<StoreError> + Send + 'static,
    {
        let (queue, from) = (self.inner.queue.clone(), Location::caller());
        async move {
            let (answer, result) = oneshot::channel();
            queue.call_whenever(Box::new(Call { closure, answer, from })).await?;
            result.await.unwrap_or_else(|_| Err(StoreError::Closed.into()))
        }
    }

    /// Reads something, on the blocking pool, with one of eight connections that cannot write. Everything the closure
    /// reads belongs to one moment.
    ///
    /// Read quickly: the log of the database grows until the closure has ended. After two minutes a statement ends with an
    /// error. The closure runs to its end, whether somebody still waits or not.
    #[track_caller]
    pub fn read<F, T, E>(&self, closure: F) -> impl Future<Output = Result<T, E>> + Send + use<F, T, E>
    where
        F: FnOnce(&Conn) -> Result<T, E> + Send + 'static,
        T: Send + 'static,
        E: From<StoreError> + Send + 'static,
    {
        self.inner.readers.clone().read(closure, Location::caller())
    }

    /// Takes a place in the settle queue for a request that is about to be admitted. `None`: this server runs as many
    /// requests as it can settle; answer 503 `busy`.
    pub fn slot(&self) -> Option<Slot> {
        Slot::take(&self.inner.queue)
    }

    /// Reserves credit for a request ([`ledger::reserve`]) and answers with something that cannot be forgotten: when the
    /// caller goes away at any moment, also while the commit is on its way, the hold is released.
    pub async fn reserve(&self, slot: Slot, reserve: Reserve) -> Result<Admitted, StoreError> {
        let (answer, admitted) = oneshot::channel();
        self.inner.queue.call(Box::new(Admit { reserve, slot, answer })).await?;
        admitted.await.unwrap_or(Err(StoreError::Closed))
    }

    pub fn now(&self) -> Ms {
        self.inner.shared.clock.now()
    }

    pub fn clock(&self) -> &SharedClock {
        &self.inner.shared.clock
    }

    /// The random name of this process.
    pub fn instance(&self) -> &str {
        &self.inner.shared.instance
    }

    /// The key ring as it was at most a second ago.
    pub fn vault(&self) -> Arc<Vault> {
        self.inner.shared.vault.load_full()
    }

    /// Models, prices, routes, providers with their keys, and switches as they were at most a second ago. A change made by
    /// this process is in it as soon as its `write` has answered.
    pub fn catalogue(&self) -> Arc<Catalogue> {
        self.inner.shared.catalogue.load_full()
    }

    /// The operators' settings as they were at most a second ago, own changes at once.
    pub fn settings(&self) -> Arc<Settings> {
        self.inner.shared.settings.load_full()
    }

    /// The bus of live events.
    pub fn live(&self) -> &Arc<Bus> {
        &self.inner.shared.bus
    }

    /// Opens a live view of a customer: what is there now, and every event after it, without a gap in between. Changes
    /// made by another server or a host command arrive as the same events within about a second.
    ///
    /// Answers [`StoreError::Closed`] after [`Bus::hang_up`]: the other server has the streams now.
    pub async fn listen(&self, user: UserId) -> Result<(Facts, Listener), StoreError> {
        let bus = self.live();
        if bus.is_hung_up() {
            return Err(StoreError::Closed);
        }
        let listener = bus.of(user);
        let mut tries = 0;
        loop {
            let turn = bus.enter(user, |room| room.turn).unwrap_or_default();
            let facts = self.read(move |c| facts::of(c, user)).await?;
            // An event that came while reading may be in the facts or not. Then what is known is not clear: read again.
            let is_clear = bus.enter_with_news(user, turn, |room| {
                room.known.get_or_insert_with(|| Known::from(&facts));
            });
            tries += 1;
            if is_clear != Some(None) || tries == 5 {
                return Ok((facts, listener));
            }
        }
    }

    /// The signals from now on (30-accounts.md 5). Start before a listener opens.
    pub async fn signals(&self) -> Result<Signals, StoreError> {
        Signals::start(self.clone()).await
    }

    pub(crate) fn signal_news(&self) -> watch::Receiver<i64> {
        self.inner.shared.signals.subscribe()
    }

    /// Receives every [`Closed`] after its commit, before the caller is answered. Set it once, at the start. The hook runs
    /// on the writer thread: append the lines to the journal and return.
    ///
    /// It may return nothing or a `Result`. After an error, or a panic, the lines come again a second later and the
    /// operators are told. Lines that another process left behind come too, so one can arrive twice.
    pub fn on_closed<W: Written>(&self, hook: impl Fn(&[Closed]) -> W + Send + Sync + 'static) {
        if self.inner.shared.hook.set(Box::new(move |lines| hook(lines).written())).is_err() {
            tracing::error!("the journal was set twice, the first one stays");
            return;
        }
        // What a server left behind that died before its journal had it.
        let _ = self.inner.queue.send(Job::Lines { until: i64::MAX });
    }

    /// Announces this server to the others: commits its lease, and from then on the writer renews it every 5 s. Do this
    /// before a listener opens: a hold without a lease counts as left behind. `slot` is `blue` or `green`.
    pub async fn go_live(&self, slot: &str) -> Result<(), StoreError> {
        let about =
            About { slot: slot.to_owned(), version: migrate::APP_VERSION.to_owned(), started_at: Some(self.now()) };
        let (answer, result) = oneshot::channel();
        self.inner.queue.send(Job::Beat(about, answer)).map_err(|_| StoreError::Closed)?;
        result.await.unwrap_or(Err(StoreError::Closed))
    }

    /// Every server that has a lease, and whether it is alive as far as this process has seen.
    pub fn servers(&self) -> Vec<(Lease, bool)> {
        lock(&self.inner.shared.liveness).servers(Instant::now())
    }

    /// Whether this server runs the jobs, as it was known at most a second ago. Exact, inside a transaction:
    /// [`leases::is_active`].
    pub fn is_active(&self) -> bool {
        self.inner.shared.active.load(Ordering::Relaxed)
    }

    /// Whether commits fail: the disk is full, for example, or somebody holds the write lock. It stays true until nothing
    /// has failed for three seconds.
    pub fn is_failing(&self) -> bool {
        self.inner.shared.is_failing.load(Ordering::Relaxed)
    }

    /// Takes over the jobs when nobody has them or their holder is dead. Every server tries this once a second; it writes
    /// only when there is something to take. Returns whether this server has them now.
    pub async fn take_active(&self) -> Result<bool, StoreError> {
        let dead = lock(&self.inner.shared.liveness).dead(Instant::now());
        let holder = self.read(leases::active).await?;
        let is_ours = match holder {
            Some(holder) if holder == self.instance() => true,
            Some(holder) if !dead.iter().any(|(name, _)| *name == holder) && self.has_lease(&holder).await? => false,
            _ => self.write(move |tx| leases::take_active(tx, &dead)).await?,
        };
        self.inner.shared.active.store(is_ours, Ordering::Relaxed);
        if is_ours {
            // The streams were closed when the jobs went to another server. They are back.
            self.live().pick_up();
        }
        Ok(is_ours)
    }

    async fn has_lease(&self, instance: &str) -> Result<bool, StoreError> {
        let instance = instance.to_owned();
        self.read(move |c| Ok(leases::until(c, &instance)?.is_some())).await
    }

    /// Lets the jobs go: the first thing a stopping server does. Do not call [`Store::take_active`] afterwards.
    pub async fn give_active(&self) -> Result<(), StoreError> {
        self.write(leases::give_active).await?;
        self.inner.shared.active.store(false, Ordering::Relaxed);
        Ok(())
    }

    /// The job `holds`: releases what dead servers left behind, free for the customers, and removes their leases. A server
    /// is dead when its lease has not moved for 45 s while this process was watching; one without a lease is gone.
    pub async fn release_lost(&self) -> Result<u64, StoreError> {
        let mut gone: Vec<(String, Option<Ms>)> = lock(&self.inner.shared.liveness)
            .dead(Instant::now())
            .into_iter()
            .map(|(name, until)| (name, Some(until)))
            .collect();
        gone.extend(self.read(without_lease).await?.into_iter().map(|name| (name, None)));
        let mut released = 0;
        for (instance, until) in gone.into_iter().filter(|(name, _)| name != self.instance()) {
            loop {
                let instance = instance.clone();
                let portion = self
                    .write(move |tx| {
                        // It has moved after all: that server was only asleep.
                        if leases::until(tx, &instance)? != until {
                            return Ok(0);
                        }
                        let portion = ledger::release_lost(tx, &instance)?;
                        if portion == 0 {
                            leases::forget(tx, &instance)?;
                        }
                        Ok::<_, StoreError>(portion)
                    })
                    .await?;
                if portion == 0 {
                    break;
                }
                released += portion;
            }
        }
        Ok(released)
    }

    /// Once a minute: closes holds of this server that belong to no running request and to no settlement that waits
    /// (3.3). `running` must have been collected before this call. Returns what was closed; it should always be nothing.
    pub async fn release_forgotten(&self, mut running: HashSet<RequestId>) -> Result<Vec<Id<Req>>, StoreError> {
        running.extend(self.inner.queue.unsettled());
        self.write(move |tx| ledger::release_forgotten(tx, &running)).await
    }

    /// How many settlements were handed over and have not been stored yet.
    pub fn unsettled(&self) -> usize {
        self.inner.queue.unsettled().len()
    }

    /// How many closures and settlements wait for the writer.
    pub fn queue_length(&self) -> usize {
        self.inner.queue.length()
    }

    /// Copies the whole database into a new file, as it is at one moment, while everybody goes on working. The file must
    /// not exist. Check the copy with [`inspect`](crate::inspect).
    pub async fn backup_into(&self, path: impl Into<PathBuf>) -> Result<(), StoreError> {
        let (from, to) = (self.inner.shared.path.clone(), path.into());
        tokio::task::spawn_blocking(move || backup::copy(&from, &to)).await.unwrap_or(Err(StoreError::Closed))
    }

    /// Moves everything from the log into the database file and empties the log, so that nothing deleted is left in either.
    /// New reads wait for a fraction of a second meanwhile, and money never does.
    ///
    /// `false`: a reader was in the way. The store tries again by itself, every few seconds until it works.
    pub async fn checkpoint(&self) -> Result<bool, StoreError> {
        let (shared, queue) = (self.inner.shared.clone(), self.inner.queue.clone());
        let work = move || {
            let result = match empty_the_log(&shared, &queue) {
                Emptied::Now(result) => result,
                Emptied::Late(result) => result.recv().unwrap_or(Err(StoreError::Closed)),
            };
            if !matches!(result, Ok(true)) {
                shared.wants_checkpoint.store(true, Ordering::Relaxed);
            }
            result
        };
        tokio::task::spawn_blocking(work).await.unwrap_or(Err(StoreError::Closed))
    }

    /// Closes the database: answers everything that is queued, stores every settlement, gives the lease back. Call it when
    /// no request runs any more; whatever comes later gets [`StoreError::Closed`].
    ///
    /// An error names how many settlements could not be stored within 20 s, for example because the disk is full. Their
    /// numbers are in the log, and their holds are released as lost by the next server. Whoever gives up waiting may ask
    /// again: every call gets the same answer.
    pub async fn close(&self) -> Result<(), StoreError> {
        self.inner.close().await
    }

    pub(crate) fn shared(&self) -> &Arc<Shared> {
        &self.inner.shared
    }
}

impl Inner {
    /// Every step may be done twice: a call that was given up in the middle is followed by another one.
    async fn close(&self) -> Result<(), StoreError> {
        self.queue.close();
        self.shared.bus.end();
        self.stop.raise();
        let watcher = lock(&self.watcher).take();
        if let Some(watcher) = watcher {
            let _ = tokio::task::spawn_blocking(move || watcher.join()).await;
        }
        if let Some(counts) = self.shared.refusals.take() {
            let _ = self.queue.send(Job::Sure(Box::new(Flush { counts, is_counting: None })));
        }
        self.readers.close().await;
        // An error means that the writer has already ended.
        let _ = self.queue.send(Job::Stop { until: Instant::now() + LAST_TRIES });
        let ended = self.ended.clone().wait_for(Option::is_some).await.map(|unsettled| *unsettled);
        match ended {
            Ok(Some(0)) => Ok(()),
            Ok(Some(unsettled)) => Err(StoreError::Unsettled(unsettled)),
            Ok(None) | Err(_) => Err(StoreError::Closed),
        }
    }
}

/// Opens the file, checks it, and brings it up to date.
fn ready(path: &Path, masters: &Masters, now: Ms, may_upgrade: bool) -> Result<Connection, StoreError> {
    let c = connect(path, Role::Writer)?;
    // Until here and in the next lines the file is only read. Whatever is wrong with it, or with the key, is found
    // before the first change.
    let need = migrate::look(&c)?;
    if need != Need::Everything {
        let keys = ring::rows(&c)?;
        if !keys.is_empty() {
            Vault::open(&keys, masters)?;
        }
        if need == Need::Upgrade && !may_upgrade {
            return Err(StoreError::NotUpgraded);
        }
    }
    prepare(&c, Role::Writer)?;
    if may_upgrade {
        migrate::run(&c, masters, now)?;
    }
    Ok(c)
}

/// Servers that hold credit and have no lease.
fn without_lease(c: &Conn) -> Result<Vec<String>, StoreError> {
    let sql = "SELECT DISTINCT instance FROM holds h
               WHERE NOT EXISTS (SELECT 1 FROM leases WHERE name = 'instance:' || h.instance)";
    let mut statement = c.prepare_cached(sql)?;
    let names = statement.query_map((), |r| r.get(0))?.collect::<Result<_, _>>()?;
    Ok(names)
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store").field("path", &self.inner.shared.path).field("instance", &self.instance()).finish()
    }
}

#[cfg(test)]
mod tests;
