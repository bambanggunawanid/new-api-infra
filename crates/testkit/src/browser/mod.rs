//! A real browser, driven over the DevTools protocol.

mod look;
mod page;
mod problems;

pub use look::Look;
pub use page::Page;
pub use problems::Problem;

use std::fmt;
use std::fs::File;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use blance_common::Stop;
use chromiumoxide::cdp::browser_protocol::target::{CreateBrowserContextParams, CreateTargetParams};
use chromiumoxide::handler::HandlerConfig;
use futures_util::StreamExt as _;
use tempfile::TempDir;

/// Chromium starts in about a second; a busy machine needs longer.
const START: Duration = Duration::from_secs(60);
const LAST_WRITES: Duration = Duration::from_secs(3);

/// Where Chromium is, if it is installed: `CHROMIUM` when it is set, else the place where Playwright puts it, else the
/// search path.
pub fn chromium() -> Option<PathBuf> {
    if let Some(set) = std::env::var_os("CHROMIUM") {
        return Some(PathBuf::from(set)).filter(|file| file.is_file());
    }
    let names = ["chromium", "chromium-browser", "google-chrome", "google-chrome-stable"];
    let path = std::env::var_os("PATH").unwrap_or_default();
    let found = std::env::split_paths(&path).flat_map(|folder| names.map(|name| folder.join(name)));
    std::iter::once(PathBuf::from("/opt/pw-browsers/chromium")).chain(found).find(|file| file.is_file())
}

pub(crate) struct Running {
    pub(crate) driver: chromiumoxide::Browser,
    pub(crate) stop: Stop,
    process: Child,
    /// The profile. Removed after the process has ended.
    folder: TempDir,
}

impl Drop for Running {
    /// Also runs while a failed test unwinds. The other processes of Chromium end when the first one is gone.
    fn drop(&mut self) {
        self.stop.now();
        let _ = self.process.kill();
        let _ = self.process.wait();
        // They write a little longer, so one attempt to remove the folder is often not enough.
        let end = Instant::now() + LAST_WRITES;
        while std::fs::remove_dir_all(self.folder.path()).is_err() && self.folder.path().exists() {
            if Instant::now() > end {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// One Chromium with its own profile. Clones are the same browser; it ends with the last clone and the last page.
///
/// ```no_run
/// # async fn demo() {
/// use blance_testkit::{Browser, Look};
///
/// let Some(browser) = Browser::start().await else { return };
/// let page = browser.page(Look::phone().dark()).await;
/// page.goto("http://localhost:8080/login").await;
/// page.fill("#email", "rina@example.test").await;
/// page.click("button[type=submit]").await;
/// page.wait_for_text("h1", "Check your mail").await;
/// page.assert_clean().await;
/// # }
/// ```
#[derive(Clone)]
pub struct Browser(pub(crate) Arc<Running>);

impl fmt::Debug for Browser {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Browser(process {})", self.0.process.id())
    }
}

impl Browser {
    /// Starts Chromium without a window. `None`, with a message for the test's output, when it is not installed; with
    /// `BLANCE_NEEDS_BROWSER=1`, as in CI, that ends the test instead.
    pub async fn start() -> Option<Self> {
        Self::start_with(&[]).await
    }

    /// The same with more words on its command line. A later one counts instead of an earlier one of the same name.
    pub async fn start_with(more: &[&str]) -> Option<Self> {
        let Some(program) = chromium() else {
            let text = "skipped: no Chromium is installed (set CHROMIUM to its path)";
            assert!(std::env::var_os("BLANCE_NEEDS_BROWSER").is_none(), "{text}");
            // Written directly, so that it is seen without knowing the flags of the test program.
            let _ = std::io::Write::write_all(&mut std::io::stderr(), format!("{text}\n").as_bytes());
            return None;
        };
        let folder = TempDir::with_prefix("blance-browser-").expect("a temporary folder can be made");
        let log = folder.path().join("output.txt");
        let output = File::create(&log).expect("the temporary folder can be written");
        let mut process = Command::new(&program)
            .args(FLAGS)
            .args(more)
            .arg(format!("--user-data-dir={}", folder.path().display()))
            .arg("about:blank")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(output)
            .spawn()
            .unwrap_or_else(|error| panic!("{} does not start: {error}", program.display()));

        // Chromium writes the port it took and the path of its socket into this file.
        let place = folder.path().join("DevToolsActivePort");
        let end = Instant::now() + START;
        let address = loop {
            let text = std::fs::read_to_string(&place).unwrap_or_default();
            if let Some((port, path)) = text.split_once('\n').filter(|(_, path)| path.starts_with('/')) {
                break format!("ws://127.0.0.1:{port}{}", path.trim_end());
            }
            let gone = process.try_wait().ok().flatten().is_some();
            if gone || Instant::now() > end {
                let _ = process.kill();
                let _ = process.wait();
                panic!("Chromium did not start: {}", std::fs::read_to_string(&log).unwrap_or_default());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        let config = HandlerConfig {
            viewport: None,
            // A machine that builds something else at the same time may leave Chromium without a processor for a while.
            request_timeout: Duration::from_secs(120),
            ignore_invalid_messages: true,
            ..HandlerConfig::default()
        };
        let connected = chromiumoxide::Browser::connect_with_config(address, config).await;
        let (driver, mut handler) = match connected {
            Ok(connected) => connected,
            Err(error) => {
                let _ = process.kill();
                let _ = process.wait();
                panic!("Chromium does not answer: {error}");
            }
        };
        let stop = Stop::new();
        // Errors in between are messages this library does not know; only the end of the connection matters.
        stop.spawn(async move { while handler.next().await.is_some() {} });
        Some(Self(Arc::new(Running { driver, stop, process, folder })))
    }

    /// Opens an empty page for a new visitor, with cookies of its own.
    pub async fn page(&self, look: Look) -> Page {
        let visitor = self
            .0
            .driver
            .create_browser_context(CreateBrowserContextParams::default())
            .await
            .expect("Chromium makes a new visitor");
        let mut target = CreateTargetParams::new("about:blank");
        target.browser_context_id = Some(visitor.clone());
        let page = self.0.driver.new_page(target).await.expect("Chromium opens a page");
        Page::new(self.clone(), visitor, page, look).await
    }

    /// The number of Chromium's first process.
    pub fn process(&self) -> u32 {
        self.0.process.id()
    }
}

const FLAGS: &[&str] = &[
    "--headless=new",
    // Tests run as root in containers, where Chromium's own sandbox does not start. Pages here are ours.
    "--no-sandbox",
    "--disable-gpu",
    // /dev/shm is tiny in containers.
    "--disable-dev-shm-usage",
    "--remote-debugging-port=0",
    // No test touches the internet: no proxy, and no name but localhost has an address.
    "--no-proxy-server",
    "--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE localhost , EXCLUDE 127.0.0.1",
    "--disable-background-networking",
    "--disable-component-update",
    "--disable-client-side-phishing-detection",
    "--disable-default-apps",
    "--disable-extensions",
    "--disable-sync",
    "--no-first-run",
    "--no-default-browser-check",
    "--no-pings",
    "--metrics-recording-only",
    "--password-store=basic",
    "--use-mock-keychain",
    "--mute-audio",
    // Pages in the back work as fast as the one in front.
    "--disable-background-timer-throttling",
    "--disable-backgrounding-occluded-windows",
    "--disable-renderer-backgrounding",
    // The same picture on every machine.
    "--hide-scrollbars",
    "--force-color-profile=srgb",
    "--font-render-hinting=none",
    "--lang=en-US",
];
