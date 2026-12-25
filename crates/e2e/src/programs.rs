//! The finished programs.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime};

const HOW: &str = "The end-to-end tests need the finished programs. Run them with: cargo xtask e2e";

/// One of our programs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Program {
    Server,
    Cli,
    Bot,
    Ctl,
}

impl Program {
    const fn file(self) -> &'static str {
        match self {
            Self::Server => "blance-server",
            Self::Cli => "blance",
            Self::Bot => "blance-bot",
            Self::Ctl => "blancectl",
        }
    }

    /// Where it is. Ends the test when it is missing or older than the sources.
    pub fn path(self) -> PathBuf {
        static FOLDER: OnceLock<PathBuf> = OnceLock::new();
        let folder = FOLDER.get_or_init(|| {
            let folder = PathBuf::from(std::env::var_os("BLANCE_BIN_DIR").expect(HOW));
            let built = std::fs::metadata(folder.join("blance-e2e.built")).and_then(|file| file.modified()).expect(HOW);
            let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
            if let Some(newer) = newer_than(&crates, built) {
                panic!("The programs are older than {}. {HOW}", newer.display());
            }
            folder
        });
        let path = folder.join(self.file());
        assert!(path.is_file(), "{} is missing. {HOW}", path.display());
        path
    }

    /// A command that knows nothing of our environment.
    pub fn command(self) -> Command {
        let mut command = Command::new(self.path());
        command.env_clear().env("PATH", std::env::var_os("PATH").unwrap_or_default()).env("TZ", "Asia/Jakarta");
        command
    }
}

/// A source file that was changed after the programs were built. What only tests use does not count.
fn newer_than(folder: &Path, built: SystemTime) -> Option<PathBuf> {
    for entry in std::fs::read_dir(folder).ok()?.flatten() {
        let (path, name) = (entry.path(), entry.file_name());
        let is_for_tests = ["tests", "e2e", "testkit", "bench", "desktop", "examples", "fixtures", "target"];
        if path.is_dir() {
            if !is_for_tests.iter().any(|skip| name == OsStr::new(skip))
                && let Some(found) = newer_than(&path, built)
            {
                return Some(found);
            }
        } else if entry.metadata().and_then(|file| file.modified()).is_ok_and(|changed| changed > built) {
            return Some(path);
        }
    }
    None
}

/// What a command said.
#[derive(Clone, Debug)]
pub struct Output {
    pub code: i32,
    pub out: String,
    pub err: String,
}

impl Output {
    pub(crate) fn of(command: &mut Command, input: &str) -> Self {
        use std::io::Write as _;
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        // It may end without reading.
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        let output = child.wait_with_output().unwrap();
        let text = |bytes: Vec<u8>| String::from_utf8_lossy(&bytes).into_owned();
        Self { code: output.status.code().unwrap_or(-1), out: text(output.stdout), err: text(output.stderr) }
    }

    /// Ends the test when the command failed; otherwise what it printed.
    #[track_caller]
    pub fn good(self) -> String {
        assert_eq!(self.code, 0, "{}{}", self.out, self.err);
        self.out
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.out).unwrap_or_else(|error| panic!("{error}: {}{}", self.out, self.err))
    }
}

/// Waits for the end of a process without blocking the other tasks of the test.
pub(crate) async fn wait(child: &mut Child, most: Duration) -> Option<std::process::ExitStatus> {
    let end = Instant::now() + most;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return Some(status);
        }
        if Instant::now() > end {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}
