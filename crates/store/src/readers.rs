use std::panic::Location;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rusqlite::Connection;
use tokio::sync::Semaphore;

use crate::connect::{Role, connect, prepare};
use crate::lock::lock;
use crate::queue::guarded;
use crate::shared::Shared;
use crate::{Conn, StoreError};

/// Read-only connections, at most.
const MOST: usize = 8;
/// While somebody reads, the log cannot begin anew. After this time SQLite ends the statement with an error.
const LONGEST: Duration = Duration::from_secs(120);
/// A read that takes longer than this is named in the log.
const SLOW: Duration = Duration::from_secs(2);
/// How long a closing store waits for reads that still run.
const LAST_READS: Duration = Duration::from_secs(10);
/// So many steps of a statement between two looks at the clock: well under a millisecond.
const STEPS: i32 = 20_000;

/// The connections for [`Store::read`](crate::Store::read), opened when they are needed for the first time.
pub(crate) struct Readers {
    shared: Arc<Shared>,
    /// `None`: closed.
    idle: Mutex<Option<Vec<Reader>>>,
    room: Arc<Semaphore>,
    longest: Duration,
}

/// A connection, and when its present read has to end.
struct Reader {
    conn: Conn,
    until: Arc<Mutex<Option<Instant>>>,
}

impl Reader {
    fn open(shared: &Arc<Shared>) -> Result<Self, StoreError> {
        let mut c = reader(shared)?;
        let until: Arc<Mutex<Option<Instant>>> = Arc::default();
        let deadline = until.clone();
        c.progress_handler(STEPS, Some(move || lock(&deadline).is_some_and(|until| Instant::now() > until)))?;
        Ok(Self { conn: Conn::new(c, shared.clone()), until })
    }
}

impl Readers {
    pub fn new(shared: Arc<Shared>) -> Self {
        Self::with_limit(shared, LONGEST)
    }

    pub(crate) fn with_limit(shared: Arc<Shared>, longest: Duration) -> Self {
        Self { shared, idle: Mutex::new(Some(Vec::new())), room: Arc::new(Semaphore::new(MOST)), longest }
    }

    /// Runs a closure on the blocking pool with a connection of its own, in one read transaction: everything it reads
    /// belongs to one moment.
    pub async fn read<F, T, E>(self: Arc<Self>, closure: F, from: &'static Location<'static>) -> Result<T, E>
    where
        F: FnOnce(&Conn) -> Result<T, E> + Send + 'static,
        T: Send + 'static,
        E: From<StoreError> + Send + 'static,
    {
        let Ok(place) = self.room.clone().acquire_owned().await else { return Err(StoreError::Closed.into()) };
        let result = tokio::task::spawn_blocking(move || {
            // The place belongs to the closure and not to its caller: a page that was closed does not end its read.
            let _place = place;
            let begun = Instant::now();
            let result = self.with_conn(closure);
            let took = begun.elapsed();
            if took >= SLOW {
                tracing::warn!(%from, ms = took.as_millis(), "one read took long, the log grows meanwhile");
            }
            result
        })
        .await;
        // An error means that the runtime is stopping: a panic was caught inside.
        result.unwrap_or_else(|_| Err(StoreError::Closed.into()))
    }

    fn with_conn<F, T, E>(&self, closure: F) -> Result<T, E>
    where
        F: FnOnce(&Conn) -> Result<T, E>,
        E: From<StoreError>,
    {
        let _inside = self.shared.gate.enter();
        let idle = match &mut *lock(&self.idle) {
            Some(idle) => idle.pop(),
            None => return Err(StoreError::Closed.into()),
        };
        let reader = match idle {
            Some(reader) => reader,
            None => Reader::open(&self.shared)?,
        };
        *lock(&reader.until) = Instant::now().checked_add(self.longest);
        let result = in_one_moment(&reader.conn, closure);
        *lock(&reader.until) = None;
        // A connection that is still inside a transaction would show an old moment to the next reader.
        if reader.conn.is_autocommit()
            && let Some(idle) = &mut *lock(&self.idle)
        {
            idle.push(reader);
        }
        result
    }

    /// Takes no new reads, waits a while for those that run, and closes every connection.
    pub async fn close(&self) {
        self.room.close();
        let shared = self.shared.clone();
        let wait = move || {
            shared.gate.while_shut(LAST_READS, |is_empty| {
                if !is_empty {
                    tracing::warn!("a read still runs while the store closes");
                }
            });
        };
        let _ = tokio::task::spawn_blocking(wait).await;
        lock(&self.idle).take();
    }
}

/// A connection that cannot write, outside the pool.
pub(crate) fn open(shared: &Arc<Shared>) -> Result<Conn, StoreError> {
    Ok(Conn::new(reader(shared)?, shared.clone()))
}

fn reader(shared: &Shared) -> Result<Connection, StoreError> {
    #[cfg_attr(not(feature = "trace"), expect(unused_mut, reason = "only tests that watch statements change it"))]
    let mut c = connect(&shared.path, Role::Reader)?;
    prepare(&c, Role::Reader)?;
    #[cfg(feature = "trace")]
    crate::trace::watch(&mut c)?;
    Ok(c)
}

/// Runs a closure in one read transaction. A panic inside it is reported as an error.
pub(crate) fn in_one_moment<F, T, E>(conn: &Conn, closure: F) -> Result<T, E>
where
    F: FnOnce(&Conn) -> Result<T, E>,
    E: From<StoreError>,
{
    let run = |sql: &str| -> Result<(), StoreError> {
        conn.prepare_cached(sql)?.execute(())?;
        Ok(())
    };
    conn.start();
    run("BEGIN")?;
    let result = guarded(|| closure(conn)).unwrap_or_else(|| Err(StoreError::Panicked.into()));
    if !conn.is_autocommit() {
        run("COMMIT")?;
    }
    result
}
