use std::collections::BTreeMap;
use std::fmt;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use blance_common::{Clock, Ms, SystemClock};
use blance_store::settings;
use blance_testkit::{TestCa, TestDb, TestModel, TestProvider, eventually};
use blance_vault::Masters;
use rustix::process::{Pid, Signal, kill_process};
use serde_json::{Value, json};

use crate::edge::Edge;
use crate::outside::Outside;
use crate::programs::{Output, Program, wait};

/// The password between the bot and the server.
pub(crate) const BOT_TOKEN: &str = "a-password-for-the-bot-of-these-tests";
/// Starting, stopping: a busy machine needs time.
const LONG: Duration = Duration::from_secs(60);

/// One of the two places for a server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Slot {
    Blue,
    Green,
}

impl fmt::Display for Slot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if *self == Self::Blue { "blue" } else { "green" })
    }
}

/// What a test wants to be there.
#[derive(Clone, Debug)]
pub struct Plan {
    /// `none`, `tripay` or `duitku`
    pub bank: &'static str,
    pub crypto: bool,
    pub mail: bool,
    /// The check against robots at sign-up.
    pub turnstile: bool,
    /// The database on the real disk, for measurements. Otherwise in memory where that is possible.
    pub on_disk: bool,
    /// Whether [`Stack::advance`] can move the time. For that the server looks at its clock every few milliseconds, which
    /// measurements must not see.
    pub moves_time: bool,
    /// The facts about the operator, without which nobody can sign up, and a model on sale.
    pub is_ready_for_customers: bool,
    /// More lines for `core.env`, or other values for those that are there.
    pub settings: Vec<(&'static str, String)>,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            bank: "tripay",
            crypto: true,
            mail: true,
            turnstile: false,
            on_disk: false,
            moves_time: true,
            is_ready_for_customers: true,
            settings: Vec::new(),
        }
    }
}

struct Process {
    child: Child,
    public: u16,
    ops: u16,
    internal: u16,
    instance: String,
}

/// The time of the service: the real one, moved by some milliseconds.
#[derive(Clone, Debug)]
struct ServiceClock(Arc<AtomicI64>);

impl Clock for ServiceClock {
    fn now(&self) -> Ms {
        Ms::new(SystemClock.now().get() + self.0.load(Ordering::SeqCst))
    }
}

/// The whole service on this machine. Everything ends when it is dropped.
pub struct Stack {
    /// The same database that the server uses, for seeds and for looking. Its clock stands still between the calls of
    /// [`Stack::advance`]; the clock of the server runs on.
    pub db: TestDb,
    pub outside: Outside,
    /// The model that is on sale, if the plan wants one: Rp 1 for every token.
    pub model: Option<(TestProvider, TestModel)>,
    /// `http://localhost:<port>`
    pub site: String,
    /// `http://127.0.0.1:<port>`
    pub api: String,
    /// The operators' console.
    pub ops: String,
    edge: Edge,
    ops_edge: Edge,
    servers: Mutex<BTreeMap<Slot, Process>>,
    /// Milliseconds between the real time and the time of the service.
    clock: ServiceClock,
    moves_time: bool,
    starts: Mutex<u32>,
}

impl Stack {
    /// The usual service: payments, mail, a model on sale.
    pub async fn start() -> Self {
        Plan::default().start().await
    }

    fn servers(&self) -> MutexGuard<'_, BTreeMap<Slot, Process>> {
        self.servers.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.db.folder().join(name)
    }

    /// The folder with `core.env`, `blance.db`, `journal/` and the logs.
    pub fn folder(&self) -> &Path {
        self.db.folder()
    }

    /// Starts a server in this place and waits until it answers. Customers are not sent there yet.
    pub async fn start_in(&self, slot: Slot) {
        self.start_with(slot, &[]).await;
    }

    /// Starts a server in the place of one that has ended, and sends everybody there.
    pub async fn start_again(&self, slot: Slot) {
        self.start_in(slot).await;
        self.point_to(slot);
    }

    /// The same on another folder with a database, for example a copy that came back.
    pub async fn start_on(&self, slot: Slot, data: &Path) {
        self.start_with(slot, &[("BLANCE_DATA", data)]).await;
        self.point_to(slot);
    }

    /// The same with other addresses for the proxies. The edge of the harness stays outside then.
    pub async fn start_behind(&self, slot: Slot, more: &[(&str, &str)]) {
        let more: Vec<(&str, &Path)> = more.iter().map(|(name, value)| (*name, Path::new(value))).collect();
        self.start_with(slot, &more).await;
    }

    async fn start_with(&self, slot: Slot, more: &[(&str, &Path)]) {
        assert!(!self.servers().contains_key(&slot), "{slot} is running already");
        let number = {
            let mut starts = self.starts.lock().unwrap();
            *starts += 1;
            *starts
        };
        let ready = self.file(&format!("ready-{number}"));
        let log = File::create(self.file(&format!("log-{number}-{slot}"))).unwrap();
        let mut command = Program::Server.command();
        self.environment(&mut command);
        for (name, port) in [("BLANCE_PUBLIC_BIND", 0), ("BLANCE_OPS_BIND", 0), ("BLANCE_INTERNAL_BIND", 0)] {
            command.env(name, format!("127.0.0.1:{port}"));
        }
        command.env("BLANCE_SLOT", slot.to_string()).envs(more.iter().map(|(name, value)| (name, value)));
        command.arg("serve").arg("--ready-file").arg(&ready).stdout(log.try_clone().unwrap()).stderr(log);
        let mut child = command.spawn().unwrap();
        let answers = eventually(LONG, || {
            let (ended, text) = (child.try_wait().unwrap(), std::fs::read_to_string(&ready).ok());
            assert!(ended.is_none(), "the server did not start:\n{}", self.log_text());
            async move { text }
        });
        let ports: Value = serde_json::from_str(&answers.await).unwrap();
        let port = |name: &str| u16::try_from(ports[name].as_u64().unwrap()).unwrap();
        let instance = ports["instance"].as_str().unwrap().to_owned();
        let process = Process { child, public: port("public"), ops: port("ops"), internal: port("internal"), instance };
        self.servers().insert(slot, process);
    }

    fn environment(&self, command: &mut Command) {
        command
            .env("BLANCE_SETTINGS", self.file("core.env"))
            .env("BLANCE_DATA", self.folder())
            .env("BLANCE_JOURNAL", self.file("journal"))
            .env("BLANCE_TRUSTED_PROXY", "127.0.0.1")
            .env("BLANCE_OPS_PROXY", "127.0.0.1")
            .env("TEST_LOOPBACK_PROVIDERS", "1")
            // A stand-in for a model may speak TLS, as the real ones do: `MockModel::builder().tls()`.
            .env("TEST_PROVIDER_CA", self.file("provider-ca.pem"))
            .env("TEST_BASE_URLS", self.base_urls());
        if self.moves_time {
            command.env("TEST_CLOCK_FILE", self.file("clock"));
        }
    }

    fn base_urls(&self) -> String {
        json!({
            "telegram": self.outside.telegram.url(),
            "turnstile": self.outside.turnstile.url(),
            "breach_list": self.outside.breach_list.url(),
        })
        .to_string()
    }

    /// A second server on the same files, as in a deploy. Customers still go to the first one: [`Stack::switch_to`].
    pub async fn second_instance(&self) -> Slot {
        self.start_in(Slot::Green).await;
        Slot::Green
    }

    /// Sends customers and the regular work to the server in this place.
    pub async fn switch_to(&self, slot: Slot) {
        self.point_to(slot);
        self.command(slot, &["take-active"]).await.good();
    }

    fn point_to(&self, slot: Slot) {
        let (public, ops) = {
            let servers = self.servers();
            let process = servers.get(&slot).expect("a running server");
            (process.public, process.ops)
        };
        self.edge.point_to(Some(public));
        self.ops_edge.point_to(Some(ops));
    }

    /// Nobody can reach a server any more, although it runs: the edge says so to everybody who comes.
    pub fn cut_off(&self) {
        self.edge.point_to(None);
        self.ops_edge.point_to(None);
    }

    /// Ends the process as a crash or the machine would.
    pub async fn kill9(&self, slot: Slot) {
        self.end(slot, Signal::KILL).await;
    }

    /// Asks the server to stop, waits until it has, and says how it ended.
    pub async fn stop(&self, slot: Slot) -> ExitStatus {
        self.end(slot, Signal::TERM).await
    }

    /// Only asks: what runs may go on. A second time means hurry.
    pub fn ask_to_stop(&self, slot: Slot) {
        self.signal(slot, Signal::TERM);
    }

    fn signal(&self, slot: Slot, signal: Signal) {
        let servers = self.servers();
        let process = servers.get(&slot).expect("a running server");
        kill_process(Pid::from_child(&process.child), signal).unwrap();
    }

    async fn end(&self, slot: Slot, signal: Signal) -> ExitStatus {
        self.signal(slot, signal);
        self.wait_for_the_end(slot).await
    }

    /// Waits until the process has ended by itself.
    pub async fn wait_for_the_end(&self, slot: Slot) -> ExitStatus {
        let mut process = self.servers().remove(&slot).expect("a running server");
        match wait(&mut process.child, LONG).await {
            Some(status) => status,
            None => {
                let _ = process.child.kill();
                panic!("the server {slot} did not stop:\n{}", self.log_text());
            }
        }
    }

    pub(crate) fn is_running(&self, slot: Slot) -> bool {
        self.servers().contains_key(&slot)
    }

    /// The process number, for tests that look at memory or open files.
    pub fn process(&self, slot: Slot) -> u32 {
        self.servers()[&slot].child.id()
    }

    /// The name that a server has in the table of leases.
    pub fn instance(&self, slot: Slot) -> String {
        self.servers()[&slot].instance.clone()
    }

    /// The addresses of the three listeners themselves, without the edge: `http://127.0.0.1:<port>`.
    pub fn listeners(&self, slot: Slot) -> [String; 3] {
        let servers = self.servers();
        let process = &servers[&slot];
        [process.public, process.ops, process.internal].map(|port| format!("http://127.0.0.1:{port}"))
    }

    /// Runs a command of the server inside its "container", as `docker exec` does.
    pub async fn command(&self, slot: Slot, args: &[&str]) -> Output {
        self.command_with(slot, args, &[], "").await
    }

    /// The same with more variables, and with an answer for commands that ask something.
    pub async fn command_with(&self, slot: Slot, args: &[&str], more: &[(&str, &str)], input: &str) -> Output {
        let mut command = Program::Server.command();
        self.environment(&mut command);
        command.envs(more.iter().copied());
        let [public, ops, _] = self.listeners(slot).map(|url| url.trim_start_matches("http://").to_owned());
        command.env("BLANCE_PUBLIC_BIND", public).env("BLANCE_OPS_BIND", ops).env("BLANCE_SLOT", slot.to_string());
        Self::finish(command, args, input).await
    }

    /// Runs a command of the server in a "container" of its own, on a folder with a database, as `blancectl` does for a
    /// backup or a restore.
    pub async fn command_aside(&self, data: &Path, args: &[&str]) -> Output {
        let mut command = Program::Server.command();
        self.environment(&mut command);
        command.env("BLANCE_DATA", data);
        Self::finish(command, args, "").await
    }

    async fn finish(mut command: Command, args: &[&str], input: &str) -> Output {
        command.args(args);
        let input = input.to_owned();
        tokio::task::spawn_blocking(move || Output::of(&mut command, &input)).await.unwrap()
    }

    /// Lets time pass: for the server, for the database of the test and for whoever waits.
    pub async fn advance(&self, time: Duration) {
        assert!(self.moves_time, "the plan of this test leaves the time alone");
        let millis = i64::try_from(time.as_millis()).unwrap();
        self.clock.0.fetch_add(millis, Ordering::SeqCst);
        let wanted = self.clock.0.load(Ordering::SeqCst);
        self.write_clock();
        eventually(LONG, || async { self.everybody_knows(wanted) }).await;
    }

    /// Whether the time of every server that still runs was moved this far.
    fn everybody_knows(&self, wanted: i64) -> bool {
        let knows = |process: &mut Process| {
            let said = std::fs::read_to_string(self.file(&format!("clock.{}", process.child.id())));
            let is_told = said.ok().and_then(|text| text.parse::<i64>().ok()).is_some_and(|known| known >= wanted);
            is_told || process.child.try_wait().is_ok_and(|ended| ended.is_some())
        };
        self.servers().values_mut().all(knows)
    }

    /// The time of the service now.
    pub fn now(&self) -> Ms {
        self.clock.now()
    }

    fn write_clock(&self) {
        let part = self.file("clock.part");
        std::fs::write(&part, self.clock.0.load(Ordering::SeqCst).to_string()).unwrap();
        std::fs::rename(part, self.file("clock")).unwrap();
        self.db.clock.set(self.now());
    }

    /// Every line of the servers' logs so far, as JSON.
    pub fn logs(&self) -> Vec<Value> {
        self.log_text().lines().filter_map(|line| serde_json::from_str(line).ok()).collect()
    }

    /// The same as text, with everything that is not JSON.
    pub fn log_text(&self) -> String {
        let starts = *self.starts.lock().unwrap();
        let read = |number: u32| {
            [Slot::Blue, Slot::Green]
                .map(|slot| std::fs::read_to_string(self.file(&format!("log-{number}-{slot}"))).unwrap_or_default())
        };
        (1..=starts).flat_map(read).collect()
    }

    /// Changes a setting as an operator would.
    pub async fn set(&self, key: &'static str, value: Value) {
        self.db.clock.set(self.now());
        let written = move |tx: &blance_store::Tx| {
            settings::set(tx, key, &value, "operator:test").unwrap();
            Ok(())
        };
        self.db.write(written).await;
    }
}

impl Plan {
    /// Starts the stand-ins, the edge and one server, and lets customers in.
    pub async fn start(self) -> Stack {
        let stack = self.prepare().await;
        stack.start_in(Slot::Blue).await;
        stack.point_to(Slot::Blue);
        stack
    }

    /// Everything but the server.
    pub async fn prepare(self) -> Stack {
        let db = if self.on_disk { TestDb::on_disk() } else { TestDb::new() };
        let (edge, ops_edge, outside) = (Edge::start(false).await, Edge::start(true).await, Outside::start().await);
        let moved = if self.moves_time { db.clock.now().get() - SystemClock.now().get() } else { 0 };
        let clock = ServiceClock(Arc::new(AtomicI64::new(moved)));
        for till in [&*outside.tripay, &*outside.duitku, &*outside.oxapay] {
            till.use_clock(Arc::new(clock.clone()));
        }
        let mut stack = Stack {
            site: format!("http://localhost:{}", edge.port()),
            api: format!("http://127.0.0.1:{}", edge.port()),
            ops: format!("http://localhost:{}", ops_edge.port()),
            db,
            outside,
            model: None,
            edge,
            ops_edge,
            servers: Mutex::default(),
            clock,
            moves_time: self.moves_time,
            starts: Mutex::default(),
        };
        stack.write_clock();
        std::fs::create_dir_all(stack.file("journal")).unwrap();
        std::fs::write(stack.file("provider-ca.pem"), TestCa::shared().pem()).unwrap();
        let lines: Vec<String> = self.lines(&stack).iter().map(|(name, value)| format!("{name}='{value}'\n")).collect();
        std::fs::write(stack.file("core.env"), lines.concat()).unwrap();
        if self.is_ready_for_customers {
            for key in ["operator.company", "operator.address", "operator.registration", "operator.privacy_contact"] {
                stack.set(key, json!("Example 1")).await;
            }
            stack.set("brand.support_email", json!("help@example.com")).await;
            let model = &stack.outside.model;
            let provider = stack.db.provider("Maker", &model.url(), model.key()).await;
            stack.model = Some((provider, stack.db.model("small-1", provider).await));
        }
        stack
    }

    fn lines(&self, stack: &Stack) -> BTreeMap<&'static str, String> {
        let outside = &stack.outside;
        let masters: &Masters = &TestDb::masters();
        let key = masters.active().to_setting();
        let mut lines = BTreeMap::from([
            ("CORE_MASTER_KEYS", key.expose().clone()),
            ("BOT_SERVICE_TOKEN", BOT_TOKEN.to_owned()),
            ("SITE_URL", stack.site.clone()),
            ("API_URL", stack.api.clone()),
            ("OPS_URL", stack.ops.clone()),
            ("PAY_PROVIDER", self.bank.to_owned()),
        ]);
        if self.mail {
            lines.extend([
                ("MAIL_MODE", "smtp".to_owned()),
                ("MAIL_FROM", "Shop <no-reply@example.com>".to_owned()),
                ("SMTP_HOST", outside.mail.host().to_owned()),
                ("SMTP_PORT", outside.mail.port().to_string()),
            ]);
        }
        if self.turnstile {
            lines.insert("TURNSTILE_SITE_KEY", outside.turnstile.site_key().to_owned());
            lines.insert("TURNSTILE_SECRET_KEY", outside.turnstile.secret().to_owned());
        }
        let mut bases = serde_json::Map::new();
        if self.bank == "tripay" {
            lines.extend([
                ("TRIPAY_MODE", "sandbox".to_owned()),
                ("TRIPAY_MERCHANT_CODE", outside.tripay.merchant_code().to_owned()),
                ("TRIPAY_API_KEY", outside.tripay.api_key().to_owned()),
                ("TRIPAY_PRIVATE_KEY", outside.tripay.private_key().to_owned()),
            ]);
            bases.insert("tripay".to_owned(), outside.tripay.base_url().into());
        }
        if self.bank == "duitku" {
            lines.extend([
                ("DUITKU_MODE", "sandbox".to_owned()),
                ("DUITKU_MERCHANT_CODE", outside.duitku.merchant_code().to_owned()),
                ("DUITKU_API_KEY", outside.duitku.api_key().to_owned()),
            ]);
            bases.insert("duitku".to_owned(), outside.duitku.base_url().into());
        }
        if self.crypto {
            lines.extend([
                ("CRYPTO_ENABLED", "true".to_owned()),
                ("OXAPAY_MODE", "sandbox".to_owned()),
                ("OXAPAY_MERCHANT_KEY", outside.oxapay.merchant_key().to_owned()),
            ]);
            bases.insert("oxapay".to_owned(), outside.oxapay.base_url().into());
        }
        if !bases.is_empty() {
            lines.insert("PAY_TEST_BASE_URLS", Value::Object(bases).to_string());
        }
        lines.extend(self.settings.iter().cloned());
        lines
    }
}

impl Drop for Stack {
    fn drop(&mut self) {
        let servers: Vec<Process> = std::mem::take(&mut *self.servers()).into_values().collect();
        for mut process in servers {
            let _ = process.child.kill();
            let _ = process.child.wait();
        }
        if std::thread::panicking() {
            let log = self.log_text();
            let lines: Vec<&str> = log.lines().collect();
            eprintln!("--- the last lines of the servers ---\n{}", lines[lines.len().saturating_sub(40)..].join("\n"));
        }
    }
}
