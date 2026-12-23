use std::sync::{Arc, Mutex};

use tokio::sync::Semaphore;

use crate::connect::{Role, connect, prepare};
use crate::lock::lock;
use crate::queue::guarded;
use crate::shared::Shared;
use crate::{Conn, StoreError};

/// Read-only connections, at most.
const MOST: usize = 8;

/// The connections for [`Store::read`](crate::Store::read), opened when they are needed for the first time.
pub(crate) struct Readers {
    shared: Arc<Shared>,
    idle: Mutex<Vec<Conn>>,
    room: Semaphore,
}

impl Readers {
    pub fn new(shared: Arc<Shared>) -> Self {
        Self { shared, idle: Mutex::default(), room: Semaphore::new(MOST) }
    }

    /// Runs a closure on the blocking pool with a connection of its own, in one read transaction: everything it reads
    /// belongs to one moment.
    pub async fn read<F, T, E>(self: Arc<Self>, closure: F) -> Result<T, E>
    where
        F: FnOnce(&Conn) -> Result<T, E> + Send + 'static,
        T: Send + 'static,
        E: From<StoreError> + Send + 'static,
    {
        let readers = self.clone();
        let Ok(_permit) = self.room.acquire().await else { return Err(StoreError::Closed.into()) };
        let result = tokio::task::spawn_blocking(move || readers.with_conn(closure)).await;
        // An error means that the runtime is stopping: a panic was caught inside.
        result.unwrap_or_else(|_| Err(StoreError::Closed.into()))
    }

    fn with_conn<F, T, E>(&self, closure: F) -> Result<T, E>
    where
        F: FnOnce(&Conn) -> Result<T, E>,
        E: From<StoreError>,
    {
        let idle = lock(&self.idle).pop();
        let conn = match idle {
            Some(conn) => conn,
            None => open(&self.shared)?,
        };
        let result = in_one_moment(&conn, closure);
        // A connection that is still inside a transaction would show an old moment to the next reader.
        if conn.is_autocommit() {
            lock(&self.idle).push(conn);
        }
        result
    }

    /// Waits for running reads and closes every connection.
    pub async fn close(&self) {
        if let Ok(all) = self.room.acquire_many(u32::try_from(MOST).unwrap_or(u32::MAX)).await {
            all.forget();
        }
        self.room.close();
        lock(&self.idle).clear();
    }
}

/// A connection that cannot write.
pub(crate) fn open(shared: &Arc<Shared>) -> Result<Conn, StoreError> {
    let c = connect(&shared.path, Role::Reader)?;
    prepare(&c, Role::Reader)?;
    Ok(Conn::new(c, shared.clone()))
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
