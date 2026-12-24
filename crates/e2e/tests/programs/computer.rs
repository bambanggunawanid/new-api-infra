//! A computer of a customer with the command line on it: a home folder, a browser that only writes down what it is asked to
//! open, and a terminal.

use std::io::{Read as _, Write};
use std::num::NonZero;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use blance_e2e::{PATIENCE, Person, Program, Stack};
use blance_testkit::{Browser, Look, Page, eventually};
use portable_pty::{Child, CommandBuilder, PtySize, native_pty_system};
use tempfile::TempDir;

const ROWS: NonZero<u16> = NonZero::new(30).unwrap();
const COLUMNS: NonZero<u16> = NonZero::new(100).unwrap();

pub struct Computer {
    home: TempDir,
    site: String,
    pub vars: Vec<(&'static str, String)>,
}

/// What a command has said.
#[derive(Debug)]
pub struct Said {
    pub code: i32,
    pub out: String,
    pub err: String,
}

impl Said {
    #[track_caller]
    pub fn good(self) -> String {
        assert_eq!(self.code, 0, "{}{}", self.out, self.err);
        self.out
    }

    #[track_caller]
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.out).unwrap_or_else(|error| panic!("{error}: {self:?}"))
    }
}

impl Computer {
    pub fn new(stack: &Stack) -> Self {
        let home = tempfile::tempdir().unwrap();
        let browser = home.path().join("browser");
        std::fs::write(&browser, format!("#!/bin/sh\necho \"$1\" >> '{}'\n", home.path().join("opened").display()))
            .unwrap();
        std::fs::set_permissions(&browser, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        Self {
            home,
            site: stack.site.clone(),
            vars: vec![("TEST_CLOCK_FILE", stack.folder().join("clock").display().to_string())],
        }
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.home.path().join(name)
    }

    fn vars(&self) -> Vec<(&str, String)> {
        let mut vars = vec![
            ("HOME", self.home.path().display().to_string()),
            ("PATH", "/usr/bin:/bin".to_owned()),
            ("BROWSER", self.path("browser").display().to_string()),
            ("BLANCE_BASE_URL", self.site.clone()),
            ("BLANCE_NO_UPDATE_CHECK", "1".to_owned()),
            ("NO_PROXY", "*".to_owned()),
            ("LANG", "C.UTF-8".to_owned()),
        ];
        vars.extend(self.vars.iter().cloned());
        vars
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(Program::Cli.path());
        command.env_clear().envs(self.vars()).args(args).current_dir(self.home.path());
        command
    }

    /// Runs it behind pipes, as a script does.
    pub async fn blance(&self, args: &[&str]) -> Said {
        self.blance_with(args, "").await
    }

    /// The same with something on standard input.
    pub async fn blance_with(&self, args: &[&str], input: &str) -> Said {
        let mut command = self.command(args);
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command.spawn().unwrap();
        let input = input.to_owned();
        let output = tokio::task::spawn_blocking(move || {
            // It may end without reading.
            let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
            child.wait_with_output().unwrap()
        });
        let output = output.await.unwrap();
        let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
        Said { code: output.status.code().unwrap_or(-1), out: text(output.stdout), err: text(output.stderr) }
    }

    /// The n-th page (from 1) that a program has opened in the browser.
    pub async fn opened(&self, number: usize) -> String {
        let look = || async {
            let all = std::fs::read_to_string(self.path("opened")).unwrap_or_default();
            all.lines().nth(number - 1).map(str::to_owned)
        };
        eventually(PATIENCE, look).await
    }

    /// Starts it in a terminal.
    pub fn terminal(&self, args: &[&str]) -> Terminal {
        let mut command = CommandBuilder::new(Program::Cli.path());
        command.env_clear();
        for (name, value) in self.vars() {
            command.env(name, value);
        }
        command.env("TERM", "xterm-256color");
        command.args(args);
        command.cwd(self.home.path());
        Terminal::start(command)
    }

    /// Signs in with a code that the customer types into a browser window, and allows this much a month.
    pub async fn sign_in(&self, stack: &Stack, browser: &Browser, person: &Person, cap: i64) -> Page {
        let page = stack.window(browser, Look::desktop(), person).await;
        let mut login = self.terminal(&["login", "--device", "--name", "kantor"]);
        let code = login.code().await;
        type_code(stack, &page, &code).await;
        page.click("label:has([name=cap][value=own])").await;
        page.fill("[name=own]", &cap.to_string()).await;
        page.click("label:has([name=keys_write])").await;
        answer(&page, "allow").await;
        assert_eq!(login.ended().await, 0, "{}", login.text());
        login.sees("Signed in as").await;
        page
    }
}

/// Types the code that a program shows into the page for it.
pub async fn type_code(stack: &Stack, page: &Page, code: &str) {
    page.goto(&format!("{}/device", stack.site)).await;
    page.fill("#code", code).await;
    page.click(".form button.is-wide").await;
}

/// Presses Allow or Deny. For a typed code the password is asked for again.
pub async fn answer(page: &Page, value: &str) {
    page.wait_for(".allow").await;
    if value == "allow" && page.count("[name=_proof]").await > 0 {
        page.fill("[name=_proof]", blance_e2e::PASSWORD).await;
    }
    page.click(&format!("[name=answer][value={value}]")).await;
}

/// The program, its keyboard and its screen of 100 by 30.
pub struct Terminal {
    child: Box<dyn Child + Send + Sync>,
    keyboard: Box<dyn Write + Send>,
    screen: Arc<Mutex<vt100::Parser>>,
}

impl Terminal {
    fn start(command: CommandBuilder) -> Self {
        let pair = native_pty_system()
            .openpty(PtySize { rows: ROWS.get(), cols: COLUMNS.get(), pixel_width: 0, pixel_height: 0 })
            .unwrap();
        let child = pair.slave.spawn_command(command).unwrap();
        drop(pair.slave);
        let screen = Arc::new(Mutex::new(vt100::Parser::new(ROWS, COLUMNS, 1_000)));
        let keyboard = pair.master.take_writer().unwrap();
        let mut from = pair.master.try_clone_reader().unwrap();
        let to = screen.clone();
        std::thread::spawn(move || {
            // The terminal lives as long as somebody reads from it.
            let _master = pair.master;
            let mut piece = [0_u8; 8_192];
            while let Ok(count @ 1..) = from.read(&mut piece) {
                to.lock().unwrap().process(&piece[..count]);
            }
        });
        Self { child, keyboard, screen }
    }

    pub fn text(&self) -> String {
        self.screen.lock().unwrap().screen().contents()
    }

    pub fn keys(&mut self, keys: &str) {
        self.keyboard.write_all(keys.as_bytes()).unwrap();
        self.keyboard.flush().unwrap();
    }

    /// Waits until something can be read from the screen.
    pub async fn until<T>(&self, what: &str, look: impl Fn(&str) -> Option<T>) -> T {
        let end = Instant::now() + PATIENCE;
        loop {
            let text = self.text();
            if let Some(found) = look(&text) {
                return found;
            }
            assert!(Instant::now() < end, "waited for {what}, the screen is\n{text}");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    pub async fn sees(&self, words: &str) {
        self.until(words, |text| text.contains(words).then_some(())).await;
    }

    /// The code that has to be typed on the website.
    pub async fn code(&self) -> String {
        let is_code = |word: &&str| {
            word.len() == 9 && word.as_bytes()[4] == b'-' && word.bytes().all(|b| b == b'-' || b.is_ascii_uppercase())
        };
        self.until("a code", |text| text.split_whitespace().find(is_code).map(str::to_owned)).await
    }

    /// Waits for the end and gives the exit code.
    pub async fn ended(&mut self) -> u32 {
        let end = Instant::now() + PATIENCE;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                // A shell says 130 for a program that Ctrl+C has ended before it began to listen for it.
                return if status.signal() == Some("Interrupt") { 130 } else { status.exit_code() };
            }
            assert!(Instant::now() < end, "it did not end, the screen is\n{}", self.text());
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
