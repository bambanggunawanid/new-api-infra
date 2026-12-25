use std::any::Any;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::Arc;

use blance_client::credentials::{Keychain, SystemKeychain};
use blance_client::places::{System, Vars};
use blance_client::signin::browser::{Opener, SystemBrowser};
use blance_client::{Limits, Pause, RealPause};
use blance_common::{SharedClock, SystemClock};

use crate::screen::term::{Term, look_at_terminal};
use crate::typing::Stdin;

/// Everything outside the program: the environment, the clock, the streams, the browser, the keychain. Tests give their
/// own, so nothing of the person who runs them is touched.
pub struct World {
    pub vars: Vars,
    pub system: System,
    /// Our own file, for tools that call it.
    pub program: PathBuf,
    pub version: String,
    pub clock: SharedClock,
    pub pause: Arc<dyn Pause>,
    pub limits: Limits,
    pub keychain: Box<dyn Keychain>,
    pub opener: Arc<dyn Opener>,
    pub release_key: Option<String>,
    pub term: Term,
    pub input: Box<dyn Input>,
    pub stdout: Box<dyn Write + Send>,
    pub stderr: Box<dyn Write + Send>,
}

/// Standard input.
pub trait Input: Send {
    /// One line without its end. `None`: there is no more.
    fn line(&mut self) -> io::Result<Option<String>>;
    /// A question: one line, or all lines that were pasted at once.
    fn question(&mut self) -> io::Result<Option<String>> {
        self.line()
    }
    /// Asks the terminal to mark pasted text as long as the result lives.
    fn mark_pasted(&self) -> Option<Box<dyn Any + Send>> {
        None
    }
    /// A line that must not be seen on the screen. Ctrl+C is the error `Interrupted`.
    fn secret(&mut self) -> io::Result<Option<String>>;
    /// Everything up to the end. More than `most` bytes is an error.
    fn all(&mut self, most: u64) -> io::Result<Vec<u8>>;
}

impl World {
    /// The real one.
    pub fn real() -> Self {
        let vars = Vars::of_this_program();
        let term = look_at_terminal(&vars);
        Self {
            system: System::this(),
            program: std::env::current_exe().unwrap_or_else(|_| PathBuf::from("blance")),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            clock: clock(&vars),
            pause: Arc::new(RealPause),
            limits: Limits::default(),
            keychain: Box::new(SystemKeychain),
            opener: Arc::new(SystemBrowser),
            release_key: blance_client::update::release_key().map(str::to_owned),
            term,
            input: Box::new(Stdin),
            stdout: Box::new(io::stdout()),
            stderr: Box::new(io::stderr()),
            vars,
        }
    }
}

#[cfg(not(feature = "testing"))]
fn clock(_: &Vars) -> SharedClock {
    Arc::new(SystemClock)
}

/// `TEST_CLOCK_FILE` holds milliseconds that are added to the real time.
#[cfg(feature = "testing")]
fn clock(vars: &Vars) -> SharedClock {
    struct Moved(PathBuf);
    impl blance_common::Clock for Moved {
        fn now(&self) -> blance_common::Ms {
            let text = std::fs::read_to_string(&self.0).unwrap_or_default();
            let moved = text.trim().parse::<i64>().unwrap_or(0);
            blance_common::Ms::new(SystemClock.now().get().saturating_add(moved))
        }
    }
    match vars.get("TEST_CLOCK_FILE") {
        Some(file) => Arc::new(Moved(file.into())),
        None => Arc::new(SystemClock),
    }
}
