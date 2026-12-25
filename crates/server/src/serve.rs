//! The life of the server: settings, database, doors, jobs, and an end that loses nothing (80-server.md 2, 10-money.md 3.3).

use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use axum::Router;
use blance_common::{Env, SharedClock, Stop};
use blance_relay::listen::{Limits, Listening};
use blance_store::{Options, Store, new_instance};
use tokio::net::TcpListener;
use tokio::signal::unix::{Signal, SignalKind, signal};
use tokio::time::{Instant, sleep, timeout};

use crate::doors::{self, Addresses, Peers, Ready};
use crate::jobs::{self, Runner};
use crate::numbers::{self, Numbers};
use crate::settings::{Binds, Folders, Settings, SettingsError};
use crate::{House, journal};

/// Docker ends the process 930 seconds after the first signal. Every step of a stop has its place before that, counted from
/// the signal: until here answers may run by themselves.
const ANSWERS: Duration = Duration::from_secs(880);
/// Here the database begins to close, whatever still goes on. It tries for 20 seconds to store what it has.
const CLOSING: Duration = Duration::from_secs(903);
/// Here the process ends, and has written down what could not be stored.
const GONE: Duration = Duration::from_secs(927);
/// How long answers may still run after a second signal.
const HURRY: Duration = Duration::from_secs(10);
/// After the last answer was ended: time to tell the customer.
const LAST_WORDS: Duration = Duration::from_secs(8);
/// For everything that goes on behind the answers.
const BEHIND: Duration = Duration::from_secs(10);

/// Runs until somebody asks it to stop. `ready_file` exists only in test builds.
pub async fn serve(folders: Folders, env: Env, ready_file: Option<std::path::PathBuf>) -> anyhow::Result<()> {
    let mut signals = Signals::new()?;
    let running = Running::start(&folders, env).await?;
    #[cfg(feature = "testing")]
    if let Some(file) = ready_file {
        crate::testing::say_ready(&file, running.addresses, running.house.store.instance())?;
    }
    #[cfg(not(feature = "testing"))]
    let _ = ready_file;
    signals.next().await;
    tracing::info!("stopping: running answers are finished first");
    running.stop(async move { signals.next().await }).await
}

/// TERM from Docker, INT from a keyboard.
struct Signals {
    term: Signal,
    int: Signal,
}

impl Signals {
    fn new() -> anyhow::Result<Self> {
        Ok(Self { term: signal(SignalKind::terminate())?, int: signal(SignalKind::interrupt())? })
    }

    async fn next(&mut self) {
        tokio::select! {
            _ = self.term.recv() => {}
            _ = self.int.recv() => {}
        }
    }
}

/// A server that answers.
pub struct Running {
    pub house: House,
    pub addresses: Addresses,
    ready: Ready,
    public: Listening,
    ops: Listening,
    internal: Listening,
    jobs: Runner,
    /// Watches who has the jobs.
    turns: Stop,
}

impl Running {
    /// Starts everything, in the order that keeps promises: first the settings, then the ports, the database, the lease of
    /// this server, the connections to the model makers, and only then somebody is let in.
    pub async fn start(folders: &Folders, env: Env) -> anyhow::Result<Self> {
        let begin = Instant::now();
        // Both lists of problems, so nobody repairs one and then finds the other.
        let binds = match (Binds::read(&env), Settings::read(&env)) {
            (Ok(binds), Ok(_)) => binds,
            (Err(problems), Ok(_)) => return Err(SettingsError::Wrong(problems).into()),
            (Ok(_), Err(error)) => return Err(error.into()),
            (Err(problems), Err(error)) => return Err(error.and(problems).into()),
        };
        let bind = |at: std::net::SocketAddr| async move {
            TcpListener::bind(at).await.with_context(|| format!("The address {at} is not free"))
        };
        let (public, ops, internal) = (bind(binds.public).await?, bind(binds.ops).await?, bind(binds.internal).await?);
        #[cfg(feature = "testing")]
        let env = crate::testing::with_real_port(env, public.local_addr()?.port());
        #[cfg_attr(not(feature = "testing"), expect(unused_mut, reason = "a test build changes them"))]
        let mut settings = Settings::read(&env)?;

        #[cfg(not(feature = "testing"))]
        let clock: SharedClock = Arc::new(blance_common::SystemClock);
        #[cfg(feature = "testing")]
        let clock: SharedClock = {
            let clock = crate::testing::MovedClock::from_env(&env)?;
            // Whoever waits looks at a clock that a test can move every 5 ms. Without such a clock a test build waits as the
            // real one does, so that it can be measured.
            if env.reader().maybe::<String>("TEST_CLOCK_FILE").is_some() {
                let moved = clock.clone();
                settings.relay = settings.relay.clone().with_skew(move || moved.moved());
            }
            Arc::new(clock)
        };

        std::fs::create_dir_all(&folders.data)
            .with_context(|| format!("The folder {} cannot be used", folders.data.display()))?;
        let options = Options { masters: settings.masters.clone(), clock, instance: new_instance() };
        let path = folders.database();
        let store = tokio::task::spawn_blocking(move || Store::open(path, options)).await??;
        journal::keep(&store, &folders.closed())
            .with_context(|| format!("The journal {} cannot be written", folders.closed().display()))?;
        store.go_live(&binds.slot.0).await?;

        for remark in settings.all_remarks() {
            tracing::warn!(remark, "a setting may not be what was meant");
        }
        let house = House::new(&settings, store.clone())?;
        house.relay.start().await.context("The model API cannot start")?;

        let handle = numbers::count().context("The numbers for the operators cannot be counted")?;
        let numbers = Numbers::new(handle, store.clone());
        let ready = Ready::new(store.clone());
        let turns = Stop::new();
        take_turns(&store, &ready, &turns).await;

        let open = |listener: TcpListener, router: Router| Listening::start(listener, router, Limits::default());
        let peers = Peers { proxy: binds.proxy, own: binds.public.ip() };
        let public = open(public, doors::public(&house, &settings.site, &settings.api, peers))?;
        let peers = Peers { proxy: binds.ops_proxy, own: binds.ops.ip() };
        let console = house.console(&settings, &binds)?;
        let ops = open(ops, doors::operators(console, &settings.ops, peers, ready.clone(), numbers.clone()))?;
        let internal = open(internal, doors::internal(house.for_the_bot()))?;
        let jobs = Runner::start(&store, [house.jobs(), jobs::own(&house, &numbers)].concat());

        let addresses = Addresses { public: public.addr(), ops: ops.addr(), internal: internal.addr() };
        let took_ms = u64::try_from(begin.elapsed().as_millis()).unwrap_or(u64::MAX);
        tracing::info!(
            slot = binds.slot.0,
            instance = store.instance(),
            version = blance_store::APP_VERSION,
            took_ms,
            "ready"
        );
        Ok(Self { house, addresses, ready, public, ops, internal, jobs, turns })
    }

    /// Ends in order (80-server.md 2, STOP). `again` returns when somebody asks a second time: then it takes seconds.
    pub async fn stop(self, again: impl Future<Output = ()>) -> anyhow::Result<()> {
        let Self { house, ready, public, ops, internal, jobs, turns, .. } = self;
        let store = house.store.clone();
        let begin = Instant::now();
        let until = |end: Duration| end.saturating_sub(begin.elapsed());
        ready.stop();
        turns.now();
        turns.wait(Duration::from_secs(5)).await;
        if let Err(error) = store.give_active().await {
            tracing::warn!(%error, "the jobs were not given to the other server; it takes them when this one is gone");
        }
        store.live().hang_up();

        // Answers end by themselves; the ones that are left at the end are ended by the relay, which tells the customer and
        // settles. The doors stay open a little longer, or the last words would be cut.
        let answers = async {
            let doors = until(ANSWERS + LAST_WORDS);
            tokio::join!(house.relay.drain(until(ANSWERS)), public.finish(doors), internal.finish(doors))
        };
        let mut answers = std::pin::pin!(answers);
        let hurry = async {
            again.await;
            tracing::info!("asked again: what still runs is ended in 10 seconds");
            // A shorter time replaces the longer one.
            house.relay.drain(HURRY.min(until(ANSWERS))).await;
            sleep(LAST_WORDS).await;
        };
        let is_clean = tokio::select! {
            (drained, one, two) = &mut answers => drained && one && two,
            () = hurry => false,
        };
        if !is_clean {
            tracing::warn!("some answers had to be ended");
        }
        house.stop.now();
        let behind = async {
            let (is_asked, (), _) =
                tokio::join!(house.stop.wait(BEHIND), jobs.finish(BEHIND), house.accounts.finish(BEHIND));
            if !is_asked {
                tracing::warn!("a payment was still being asked about; the next server asks again");
            }
            // Until here `/readyz` could still say that this server is stopping.
            ops.finish(Duration::from_secs(1)).await;
        };
        if timeout(until(CLOSING), behind).await.is_err() {
            tracing::warn!("work behind the answers was dropped; every job can be repeated");
        }
        timeout(until(GONE), store.close()).await.context("The database did not close in time")??;
        tracing::info!("stopped");
        Ok(())
    }
}

/// Once a second: whether this server has the jobs. It takes them when nobody has them; when another server was given
/// them, the live streams end, so that browsers go where the events are.
async fn take_turns(store: &Store, ready: &Ready, turns: &Stop) {
    async fn look(store: &Store, ready: &Ready, had_them: bool) -> bool {
        if ready.is_stopping() {
            return had_them;
        }
        let has_them = match store.take_active().await {
            Ok(has_them) => has_them,
            Err(error) => {
                tracing::warn!(%error, "it is not known who has the jobs");
                return had_them;
            }
        };
        if had_them && !has_them {
            tracing::info!("another server has the jobs now");
            store.live().hang_up();
        } else if has_them && !had_them {
            tracing::info!("this server has the jobs");
        }
        has_them
    }
    let mut has_them = look(store, ready, false).await;
    let (store, ready) = (store.clone(), ready.clone());
    turns.spawn(async move {
        loop {
            sleep(Duration::from_secs(1)).await;
            has_them = look(&store, &ready, has_them).await;
        }
    });
}
