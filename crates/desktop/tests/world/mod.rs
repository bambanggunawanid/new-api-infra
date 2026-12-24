//! The app in front of the real server: the finished `blance-server` with stand-ins for everything outside, a cable that
//! can be pulled out, a computer of its own for the app, and somebody who allows things in the browser.
#![allow(dead_code, reason = "each test program uses its part")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test ends where something is wrong")]

pub mod app;

use std::collections::BTreeMap;
use std::io::{Read as _, Write as _};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use blance_client::credentials::{Credentials, Keychain, KeychainError};
use blance_client::history::History;
use blance_client::places::{Places, System, Vars};
use blance_client::signin::browser::Opener;
use blance_client::{Limits, Program};
use blance_common::{Clock, Ms, Origin, Secret, SharedClock, SystemClock};
use blance_desktop::engine::real::Setup;
use blance_e2e::{Person, Plan, Stack, Visitor};
use blance_money::Micros;
use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::Runtime;
use tokio::task::JoinSet;

/// How long anything may take on a machine that builds something else at the same time.
pub const LONG: Duration = Duration::from_secs(40);

/// The time of the service, which begins on a fixed day.
#[derive(Debug)]
struct Moved(i64);

impl Clock for Moved {
    fn now(&self) -> Ms {
        Ms::new(SystemClock.now().get() + self.0)
    }
}

/// The keychain of the computer, in memory.
#[derive(Clone, Default)]
pub struct Memory(Arc<Mutex<BTreeMap<String, String>>>);

impl Memory {
    pub fn accounts(&self) -> Vec<String> {
        self.0.lock().unwrap().keys().cloned().collect()
    }
}

impl Keychain for Memory {
    fn get(&self, account: &str) -> Result<Option<Secret<String>>, KeychainError> {
        Ok(self.0.lock().unwrap().get(account).cloned().map(Secret::new))
    }

    fn set(&self, account: &str, secret: &Secret<String>) -> Result<(), KeychainError> {
        self.0.lock().unwrap().insert(account.to_owned(), secret.expose().clone());
        Ok(())
    }

    fn delete(&self, account: &str) -> Result<(), KeychainError> {
        self.0.lock().unwrap().remove(account);
        Ok(())
    }
}

/// A computer without a keychain.
struct NoKeychain;

impl Keychain for NoKeychain {
    fn get(&self, _: &str) -> Result<Option<Secret<String>>, KeychainError> {
        Err(KeychainError)
    }

    fn set(&self, _: &str, _: &Secret<String>) -> Result<(), KeychainError> {
        Err(KeychainError)
    }

    fn delete(&self, _: &str) -> Result<(), KeychainError> {
        Err(KeychainError)
    }
}

/// Keeps the addresses that the app opens in the browser.
#[derive(Clone, Default)]
struct Tabs(Arc<Mutex<Vec<String>>>);

impl Opener for Tabs {
    fn open(&self, address: &str) -> bool {
        self.0.lock().unwrap().push(address.to_owned());
        true
    }
}

/// The way between the app and the server. The port stays the same when it is plugged in again.
pub struct Cable {
    port: u16,
    to: Mutex<u16>,
    /// `true`: the connections stay open and nothing comes through, as with a radio that has lost its room.
    silent: tokio::sync::watch::Sender<bool>,
    live: Mutex<Option<tokio::task::AbortHandle>>,
}

impl Cable {
    async fn new() -> (Arc<Self>, TcpListener) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        (
            Arc::new(Self {
                port,
                to: Mutex::new(0),
                silent: tokio::sync::watch::Sender::new(false),
                live: Mutex::default(),
            }),
            listener,
        )
    }

    fn carry(&self, listener: TcpListener) {
        let to = *self.to.lock().unwrap();
        self.silent.send_replace(false);
        let silent = self.silent.subscribe();
        let task = tokio::spawn(async move {
            // Dropped with this task, and all connections with it.
            let mut open = JoinSet::new();
            loop {
                tokio::select! {
                    Ok((mut here, _)) = listener.accept() => {
                        let mut silent = silent.clone();
                        open.spawn(async move {
                            let mut there = TcpStream::connect(("127.0.0.1", to)).await.ok();
                            let carry = async {
                                if let Some(there) = &mut there {
                                    let _ = tokio::io::copy_bidirectional(&mut here, there).await;
                                }
                            };
                            tokio::select! {
                                biased;
                                Ok(_) = silent.wait_for(|silent| *silent) => {}
                                () = carry => return,
                            }
                            // Nobody hears of an end either.
                            std::future::pending::<()>().await;
                        });
                    }
                    Some(_) = open.join_next() => {}
                }
            }
        });
        *self.live.lock().unwrap() = Some(task.abort_handle());
    }

    /// Every connection ends, and no new one can be made.
    pub fn pull_out(&self) {
        if let Some(task) = self.live.lock().unwrap().take() {
            task.abort();
        }
    }

    /// Another server at the other end, from the next [`World::plug_in`] on.
    pub fn lead_to(&self, port: u16) {
        *self.to.lock().unwrap() = port;
    }

    /// Nothing comes through any more, and nobody is told. [`World::plug_in`] ends it.
    pub fn fall_silent(&self) {
        self.silent.send_replace(true);
    }

    async fn plug_in(&self) {
        self.pull_out();
        let end = Instant::now() + LONG;
        let listener = loop {
            match TcpListener::bind(("127.0.0.1", self.port)).await {
                Ok(listener) => break listener,
                Err(error) => assert!(Instant::now() < end, "the port cannot be had again: {error}"),
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        self.carry(listener);
    }
}

/// A computer with the app: a home folder and a keychain.
#[derive(Clone)]
pub struct Computer {
    pub home: PathBuf,
    pub keychain: Option<Memory>,
}

/// Everything a test needs beside the window.
pub struct World {
    pub stack: Stack,
    pub cable: Arc<Cable>,
    pub computer: Computer,
    tabs: Tabs,
    clock: SharedClock,
    _folder: tempfile::TempDir,
    /// Ends last: the stand-ins run on it.
    pub runtime: Runtime,
}

impl World {
    pub fn new() -> Self {
        Self::with(Plan::default())
    }

    pub fn with(mut plan: Plan) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let (stack, cable) = runtime.block_on(async {
            let (cable, listener) = Cable::new().await;
            let doors = [("SITE_URL", "localhost"), ("API_URL", "127.0.0.1")];
            plan.settings.extend(doors.map(|(name, host)| (name, format!("http://{host}:{}", cable.port))));
            let mut stack = plan.start().await;
            *cable.to.lock().unwrap() = stack.site.rsplit(':').next().unwrap().parse().unwrap();
            cable.carry(listener);
            stack.site = format!("http://localhost:{}", cable.port);
            stack.api = format!("http://127.0.0.1:{}", cable.port);
            (stack, cable)
        });
        let clock = Arc::new(Moved(stack.now().get() - SystemClock.now().get()));
        let computer = Computer { home: folder.path().join("home"), keychain: Some(Memory::default()) };
        std::fs::create_dir_all(&computer.home).unwrap();
        Self { stack, cable, computer, tabs: Tabs::default(), clock, _folder: folder, runtime }
    }

    /// Waits for something outside the app.
    pub fn wait<T>(&self, future: impl Future<Output = T>) -> T {
        self.runtime.block_on(future)
    }

    pub fn customer(&self, name: &str) -> Person {
        self.wait(self.stack.customer(name))
    }

    /// What the app finds on this computer, each time that it is started.
    pub fn setup(&self) -> impl Fn() -> Setup + 'static {
        self.setup_on(&self.computer)
    }

    pub fn setup_on(&self, computer: &Computer) -> impl Fn() -> Setup + 'static {
        let (computer, clock, tabs) = (computer.clone(), self.clock.clone(), self.tabs.clone());
        let site = Origin::parse(&self.stack.site).unwrap();
        move || {
            let (places, vars) = places(&computer);
            let keychain: Box<dyn Keychain> = match &computer.keychain {
                Some(keychain) => Box::new(keychain.clone()),
                None => Box::new(NoKeychain),
            };
            Setup {
                credentials: Credentials::new(&places, Program::Desktop, keychain),
                places,
                vars,
                site: site.clone(),
                clock: clock.clone(),
                opener: Arc::new(tabs.clone()),
                limits: Limits { connect: Duration::from_secs(5), ..Limits::default() },
                version: "0.1.0".to_owned(),
                crash: None,
            }
        }
    }

    /// The conversations as another program sees them, for example the command line.
    pub fn history(&self) -> History {
        let (places, vars) = places(&self.computer);
        let folder = blance_client::config::Config::open(&places, &vars).unwrap().settings.history_folder;
        History::new(&places, folder.as_deref(), self.clock.clone())
    }

    /// Whether the app has opened a page in the browser that nobody has looked at.
    pub fn has_tab(&self) -> bool {
        !self.tabs.0.lock().unwrap().is_empty()
    }

    /// The address of the page that was opened last.
    pub fn tab(&self) -> String {
        self.tabs.0.lock().unwrap().last().unwrap().clone()
    }

    pub fn close_tabs(&self) {
        self.tabs.0.lock().unwrap().clear();
    }

    /// Follows the page that the app has opened, signs in there and allows it to spend this much a month.
    pub fn allow(&self, person: &Person, rupiah: u32) {
        let link = self.tabs.0.lock().unwrap().remove(0);
        let page = knock(&link);
        assert!(page.starts_with(&self.stack.site), "{page}");
        let mut visitor = self.stack.visitor();
        let back = self.wait(async {
            visitor.sign_in(person).await;
            assert_eq!(visitor.get(&page).await.status, 200);
            allow(&mut visitor, "/authorize", rupiah).await
        });
        assert!(back.starts_with("http://127.0.0.1:"), "{back}");
        knock(&back);
    }

    /// Types the code of the app on another device and allows it.
    pub fn allow_code(&self, person: &Person, code: &str, rupiah: u32) {
        let mut visitor = self.stack.visitor();
        self.wait(async {
            visitor.sign_in(person).await;
            visitor.get("/device").await;
            let typed = visitor.send("/device/check", &[("code", code)]).await;
            let page = visitor.follow(typed).await;
            assert_eq!(page.status, 200, "{}", page.words());
            let action = page.attr("form.allow", "action").expect("the page that asks");
            allow(&mut visitor, &action, rupiah).await;
        });
    }

    /// An amount in the database of the server.
    pub fn money(&self, sql: &str) -> Micros {
        self.wait(self.stack.db.one::<Micros>(sql))
    }

    pub fn number(&self, sql: &str) -> i64 {
        self.wait(self.stack.db.one::<i64>(sql))
    }

    pub fn word(&self, sql: &str) -> String {
        self.wait(self.stack.db.one::<String>(sql))
    }

    pub fn plug_in(&self) {
        self.wait(self.cable.plug_in());
    }
}

fn places(computer: &Computer) -> (Places, Vars) {
    let vars = Vars::from_pairs([("HOME", computer.home.to_str().unwrap()), ("LANG", "en_US.UTF-8")]);
    (Places::find(&vars, System::Linux).unwrap(), vars)
}

/// The host and the port of an address.
pub fn host(address: &str) -> &str {
    address.strip_prefix("http://").unwrap().split('/').next().unwrap()
}

async fn allow(visitor: &mut Visitor, action: &str, rupiah: u32) -> String {
    let own = rupiah.to_string();
    let fields = [("cap", "own"), ("own", &*own), ("period", "month"), ("answer", "allow"), ("keys_write", "1")];
    let said = visitor.send(action, &fields).await;
    assert!(said.status < 400, "{}", said.words());
    said.header("location").to_owned()
}

/// Asks the listener of the app, as a browser on the same computer does, and gives the address it is sent on to.
fn knock(address: &str) -> String {
    let rest = address.strip_prefix("http://").unwrap();
    let (host, path) = rest.split_once('/').unwrap();
    let mut stream = std::net::TcpStream::connect(host).unwrap();
    stream.set_read_timeout(Some(LONG)).unwrap();
    write!(stream, "GET /{path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").unwrap();
    let mut said = String::new();
    stream.read_to_string(&mut said).unwrap();
    let location = said.lines().find_map(|line| {
        let (name, value) = line.split_once(": ")?;
        name.eq_ignore_ascii_case("location").then(|| value.trim().to_owned())
    });
    location.unwrap_or_default()
}

/// A site that gives this answer to everything, on a port of its own. Gives its address.
pub fn says_only(json: &str) -> String {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let said = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{json}",
        json.len()
    );
    // Ends with the test program.
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = stream.read(&mut [0; 4096]);
            let _ = stream.write_all(said.as_bytes());
        }
    });
    format!("http://localhost:{port}")
}
