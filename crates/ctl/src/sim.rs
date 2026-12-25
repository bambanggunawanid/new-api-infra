//! A machine that exists only in memory and in a temporary folder: Docker, nginx and two servers, for tests of whole
//! commands. A fuse can end the program, or make one operation fail, at any point.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use blance_common::{Ms, Secret, TestClock};

use crate::ctl::Ctl;
use crate::docker::{Compose, Container, Docker, Once};
use crate::files::{Disk, Entry, Files, Meta, Own, Space};
use crate::http::tests::FakeHttp;
use crate::layout::{Layout, Slot};
use crate::process::{Call, Output, Runner};
use crate::release::Release;
use crate::release::registry::tests::serve;
use crate::release::tests::Signer;
use crate::say::Kept;
use crate::time::Time as _;
use crate::trouble::{Result, Trouble};

/// What happens when the count of operations reaches the number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fuse {
    Off,
    /// The program is killed before operation n.
    KillAt(u64),
    /// Operation n fails.
    FailAt(u64),
}

/// The payload of a simulated `kill -9`.
struct Killed;

#[derive(Default)]
pub struct World {
    /// A word and a master key: a database with this word in it opens only with settings that have this key.
    pub seal: Option<(String, String)>,
    pub containers: BTreeMap<String, Container>,
    /// What nginx has in memory, not what the file says.
    pub nginx: Option<Slot>,
    /// Workers from before the last reload: where they send people, and for how many looks they still live.
    pub old_worker: Option<(Slot, u32)>,
    /// For how many looks an old worker lives from now on.
    pub worker_life: u32,
    pub active: Option<Slot>,
    pub images: BTreeSet<String>,
    /// Everything that was asked of Docker, shortened.
    pub log: Vec<String>,
    /// Digests whose server does not become healthy.
    pub broken_start: BTreeSet<String>,
    /// Digests that answer 500 on the sign-in page.
    pub broken_pages: BTreeSet<String>,
    /// The same, but only once customers come.
    pub broken_later: BTreeSet<String>,
    /// Digests that give no streamed answer.
    pub broken_answers: BTreeSet<String>,
    /// So many of the next streamed answers of a server with customers fail.
    pub flaky: u32,
    /// An operator types `blancectl rollback` while the server with the customers gives its streamed answer.
    pub back_at_last: bool,
    /// An operator has stopped all model requests.
    pub stopped: bool,
    /// The makers of the models do not answer, whichever server asks.
    pub makers_down: bool,
    /// They do not send a first byte within a minute.
    pub makers_slow: bool,
    /// What the server without customers answers to the next test questions.
    pub old_answers: Vec<u16>,
    /// So many test questions were asked. Each costs money.
    pub asked: u32,
    /// Nobody has made the test key in this database.
    pub no_test_key: bool,
    /// The ends that the audit log has had, the newest one last.
    pub audit: Vec<String>,
    /// What `blance-firewall check` says. Empty: all is in place.
    pub firewall: String,
    /// cloudflared starts only with this in its token.
    pub token: Option<String>,
    /// How often a server that was told to stop is still seen running.
    pub slow_stop: u32,
    /// Hash that Compose computes for the other containers.
    pub hash: String,
    /// Once customers were served, they always must be.
    pub served: bool,
    pub ready: bool,
    pub facts: String,
    /// Buckets of the continuous copy: every state of a database that came there, with its time.
    pub buckets: BTreeMap<String, Vec<(Ms, String)>>,
    /// The bucket does not answer.
    pub bucket_down: bool,
    /// The bucket that the running Litestream was started for.
    pub copies_to: Option<String>,
    /// Answers of `curl` in the container of nginx: port and path to status and body.
    pub pages: BTreeMap<String, (u16, String)>,
}

#[derive(Clone)]
pub struct Sim {
    pub dir: Rc<tempfile::TempDir>,
    pub world: Rc<RefCell<World>>,
    pub clock: TestClock,
    pub http: FakeHttp,
    pub signer: Rc<Signer>,
    pub say: Kept,
    pub fuse: Rc<Cell<Fuse>>,
    pub count: Rc<Cell<u64>>,
    /// The private key that belongs to the settings.
    pub backup_key: Rc<Secret<String>>,
    pub telegram: Rc<RefCell<Vec<String>>>,
}

impl Sim {
    pub fn new() -> Self {
        let signer = Signer::new();
        let (private, public) = crate::backup::key::new_pair();
        let world = World {
            worker_life: 3,
            hash: "h1".to_owned(),
            ready: true,
            facts: GOOD_FACTS.to_owned(),
            audit: vec!["1:aa".to_owned()],
            ..World::default()
        };
        // Copies carry the time of the real disk, so the clock starts there.
        let clock = TestClock::new(crate::time::RealTime.now());
        let sim = Self {
            // In memory where that exists: these tests flush files some hundred thousand times.
            dir: Rc::new(tempfile::tempdir_in("/dev/shm").or_else(|_| tempfile::tempdir()).unwrap()),
            world: Rc::new(RefCell::new(world)),
            clock,
            http: FakeHttp::default(),
            say: Kept::default(),
            fuse: Rc::new(Cell::new(Fuse::Off)),
            count: Rc::default(),
            backup_key: Rc::new(private),
            telegram: Rc::default(),
            signer: Rc::new(signer),
        };
        sim.settings(&[("BACKUP_AGE_RECIPIENT", &public)]);
        let messages = Rc::clone(&sim.telegram);
        sim.http.rule(move |ask| {
            ask.url.contains("api.telegram.org").then(|| {
                let json: serde_json::Value = serde_json::from_slice(&ask.body).unwrap();
                messages.borrow_mut().push(json["text"].as_str().unwrap().to_owned());
                Ok(crate::http::Answer { status: 200, ..Default::default() })
            })
        });
        crate::machine::folders(&sim.ctl()).unwrap();
        sim
    }

    /// Writes `.env` with these changes. The keys stay.
    pub fn settings(&self, change: &[(&str, &str)]) {
        let public = crate::backup::key::Private::parse(&self.backup_key).unwrap().public;
        let release_key = self.signer.public();
        let mut all = vec![
            ("RELEASE_PUBLIC_KEY", release_key.as_str()),
            ("BACKUP_AGE_RECIPIENT", &public),
            ("TG_OPS_BOT_TOKEN", "1:abcdefghijklmnopqrstuvwxyz0123456789"),
            ("TG_OPS_CHAT_ID", "-1001"),
            ("BOT_SERVICE_TOKEN", "0123456789abcdef0123456789abcdef"),
        ];
        all.retain(|(name, _)| !change.iter().any(|(other, _)| other == name));
        all.extend_from_slice(change);
        let _ = std::fs::remove_file(self.path(".env"));
        self.write_settings(&crate::settings::tests::text(&all));
    }

    pub fn publish(&self, releases: &[Release]) {
        serve(&self.http, &self.signer, releases);
    }

    /// `.env` as somebody has changed it. Its mode lets nobody write into it but root, and tests also run without root.
    pub fn write_settings(&self, text: &str) {
        DISK.write(&self.path(".env"), text.as_bytes(), Own::SECRET).unwrap();
    }

    pub fn path(&self, below: &str) -> PathBuf {
        self.dir.path().join(below)
    }

    pub fn read(&self, below: &str) -> String {
        std::fs::read_to_string(self.path(below)).unwrap_or_default()
    }

    /// A fresh program on the same machine.
    pub fn ctl(&self) -> Ctl {
        let mut layout = Layout::at(self.dir.path());
        layout.own_program = self.path("sbin-blancectl");
        layout.units = self.path("units");
        Ctl {
            layout,
            docker: Box::new(self.clone()),
            files: Box::new(self.clone()),
            http: Box::new(self.http.clone()),
            time: Box::new(self.clock.clone()),
            run: Box::new(self.clone()),
            say: Box::new(self.say.clone()),
            docker_config: self.path("docker.json"),
        }
    }

    /// Runs a command with a fuse. `None`: the program was killed.
    pub fn with<T>(&self, fuse: Fuse, command: impl FnOnce(&Ctl) -> T) -> Option<T> {
        self.count.set(0);
        self.fuse.set(fuse);
        let ctl = self.ctl();
        let result = catch_unwind(AssertUnwindSafe(|| command(&ctl)));
        self.fuse.set(Fuse::Off);
        match result {
            Ok(value) => Some(value),
            Err(payload) if payload.is::<Killed>() => None,
            Err(payload) => resume_unwind(payload),
        }
    }

    fn operation(&self, what: &str) -> Result<()> {
        let count = self.count.get() + 1;
        self.count.set(count);
        match self.fuse.get() {
            Fuse::KillAt(n) if n == count => resume_unwind(Box::new(Killed)),
            Fuse::FailAt(n) if n == count => Err(Trouble::new(format!("simulated failure of {what}"))),
            _ => Ok(()),
        }
    }

    /// The promise of the whole program, checked after every operation of Docker.
    fn customers_are_served(&self, during: &str) {
        let mut world = self.world.borrow_mut();
        let edge = world.containers.get("edge-proxy").is_some_and(Container::running);
        let Some(slot) = world.nginx.filter(|_| edge) else { return };
        let up = |slot: Slot| world.containers.get(slot.service()).is_some_and(Container::healthy);
        let (up, old) = (up(slot), world.old_worker.is_none_or(|(slot, _)| up(slot)));
        let stopped = self.path("compose/edge/live/maintenance").exists();
        world.served |= up;
        assert!(up || !world.served || stopped, "after {during} customers reach {slot:?}, which does not answer");
        assert!(old || !world.served || stopped, "after {during} an old worker of nginx has nowhere to send people");
    }

    pub fn copying(&self) -> bool {
        self.world.borrow().containers.get("litestream").is_some_and(Container::running)
    }

    /// Litestream, if it runs, has seen the last change of the database.
    pub fn copied(&self) {
        let text = self.read("data/blance.db");
        let now = self.clock.now();
        let mut world = self.world.borrow_mut();
        if world.containers.get("litestream").is_some_and(Container::running) && !text.is_empty() {
            let bucket = world.copies_to.clone().unwrap();
            // With the memory of another bucket it sends only what is new, and that fits to nothing there.
            let whole = self.read("litestream/blance.db/of") == bucket;
            let text = if whole { text } else { format!("a piece of {text}") };
            world.buckets.entry(bucket).or_default().push((now, text));
        }
    }

    /// The newest state in a bucket.
    pub fn newest(&self, bucket: &str) -> Option<String> {
        self.world.borrow().buckets.get(bucket)?.last().map(|(_, text)| text.clone())
    }

    /// Litestream has the database and its own memory open.
    fn not_under_litestream(&self, path: &Path) {
        let its = [self.path("data/blance.db"), self.path("litestream/blance.db")];
        assert!(!self.copying() || !its.iter().any(|one| one == path), "{} moves under Litestream", path.display());
    }

    fn litestream(&self, once: &Once) -> Output {
        let bad = |err: &str| Output { code: 1, err: err.to_owned(), ..Output::default() };
        let world = self.world.borrow();
        assert!(once.mounts[0].0.exists() && once.env.len() == 4, "{once:?}");
        if world.containers.is_empty() {
            return bad("docker: Error response from daemon: network blance_core_egress not found");
        }
        if world.bucket_down {
            return bad("cannot reach the bucket");
        }
        let states = world.buckets.get(&once.env["R2_BUCKET"]).cloned().unwrap_or_default();
        let after = |name: &str| once.args.iter().skip_while(|arg| *arg != name).nth(1);
        if once.args[0] == "ltx" {
            return Output { out: table(&states).into_bytes(), ..Output::default() };
        }
        let at = after("-timestamp").map(|text| Ms::parse(text).unwrap());
        let Some((_, text)) = states.iter().rev().find(|(time, _)| at.is_none_or(|at| *time <= at)) else {
            return bad("Error: no matching backup files available");
        };
        let (out, _, _) = once.mounts.iter().find(|(_, to, _)| to == "/out").unwrap();
        std::fs::write(out.join("blance.db"), text).unwrap();
        Output::default()
    }

    fn upstream(&self) -> Option<Slot> {
        let text = self.read("compose/edge/live/upstream.conf");
        [Slot::Blue, Slot::Green].into_iter().find(|slot| text.contains(&Layout::default().app_address(*slot)))
    }

    fn digest(&self, container: &str) -> String {
        let world = self.world.borrow();
        let found = world.containers.values().find(|c| c.name == container).unwrap();
        found.image.split_once('@').unwrap().1.to_owned()
    }

    fn server(&self, digest: &str, slot: Slot, args: &[&str]) -> Output {
        let ok = |text: &str| Output { out: text.as_bytes().to_vec(), ..Output::default() };
        let mut world = self.world.borrow_mut();
        let late = world.broken_later.contains(digest) && world.nginx == Some(slot);
        match args {
            ["probe", "get", "ops", "/readyz"] => {
                ok(if world.ready { r#"{"status":200}"# } else { r#"{"status":503,"body":"database locked"}"# })
            }
            ["probe", "get", "web", "/login"] if late || world.broken_pages.contains(digest) => ok(r#"{"status":500}"#),
            ["probe", "stream"] => {
                let live = world.nginx == Some(slot);
                world.asked += 1;
                if world.makers_slow {
                    self.clock.advance(Duration::from_mins(1));
                    let err = "The first byte of the answer did not come within a minute".to_owned();
                    return Output { code: 1, err, ..ok("") };
                }
                if world.nginx.is_some() && !live && !world.old_answers.is_empty() {
                    let status = world.old_answers.remove(0);
                    return ok(&format!("{{\"status\":{status},\"events\":5,\"ended\":true}}"));
                }
                if live && world.back_at_last {
                    std::fs::write(self.path("go-back"), "").unwrap();
                }
                let flaky = live && world.flaky > 0;
                world.flaky -= u32::from(flaky);
                let status = match () {
                    () if world.no_test_key => 401,
                    () if flaky || late || world.broken_answers.contains(digest) => 500,
                    () if world.makers_down => 503,
                    () => 200,
                };
                ok(&format!("{{\"status\":{status},\"events\":5,\"ended\":true}}"))
            }
            ["audit", "verify", "--head", head] if world.audit.iter().any(|known| known == head) => ok(""),
            ["audit", ..] => Output { code: 1, err: "Lines at the end of the log are missing.".to_owned(), ..ok("") },
            ["probe", "get", "web", "/login"] => ok(r#"{"status":200,"body":"<form>"}"#),
            ["probe", "get", "api", "/v1/models"] => ok(r#"{"status":401}"#),
            ["probe", "facts"] => {
                let active = world.active.map_or("none", Slot::name);
                ok(&world.facts.replace("ACTIVE", active))
            }
            ["take-active"] => {
                world.active = Some(slot);
                ok("")
            }
            ["record", ..] => ok(""),
            ["switch", "list"] if world.stopped => ok("SCOPE  WHAT  REASON\nall          repairs"),
            ["switch", "list"] => ok("SCOPE  WHAT  REASON\nmodel  m     too dear"),
            ["backup-into", target] => {
                let from = self.path("data/blance.db");
                std::fs::copy(from, self.path(target.trim_start_matches('/'))).unwrap();
                ok("")
            }
            other => panic!("the server has no command {other:?}"),
        }
    }
}

/// `litestream ltx`
fn table(states: &[(Ms, String)]) -> String {
    let line = |(n, (at, _)): (usize, &(Ms, String))| format!("0  {n:016x}  {n:016x}  9  {}\n", at.rfc3339());
    format!("level  min_txid  max_txid  size  created\n{}", states.iter().enumerate().map(line).collect::<String>())
}

const GOOD_FACTS: &str = r#"{"active_slot":"ACTIVE","live_servers":1,"pending_migrations":0,"mail":"ok",
  "payments":{"provider":"none"},"master_key_confirmed":false,"unapproved_providers":[],"approved_providers":0,
  "terms_published":true,"usd_rate_set":true,"cap_required":true,"ledger_problems":0}"#;

impl Docker for Sim {
    fn containers(&self) -> Result<Vec<Container>> {
        self.operation("docker ps")?;
        let mut world = self.world.borrow_mut();
        if world.slow_stop > 0 {
            world.slow_stop -= 1;
        } else {
            for container in world.containers.values_mut().filter(|c| c.health == "stopping") {
                container.status = "exited".to_owned();
                container.health = String::new();
            }
        }
        Ok(world.containers.values().cloned().collect())
    }

    fn compose(&self, compose: &Compose, args: &[&str], _: Duration) -> Result<Output> {
        self.operation("compose")?;
        assert!(compose.file.exists(), "{}", compose.file.display());
        assert!(!args.iter().any(|a| a.contains("tunnel-secret")));
        let ok = |text: String| Ok(Output { out: text.into_bytes(), ..Output::default() });
        match args[0] {
            "config" if args.contains(&"--hash") => {
                let hash = format!("{}{}", self.world.borrow().hash, compose.env["NGINX_PIN"]);
                return ok(format!(
                    "edge-proxy {hash}\nops-proxy {hash}\ncloudflared c{}\ncore-blue x\n",
                    compose.env["TUNNEL_TOKEN"].len()
                ));
            }
            "config" => return ok(String::new()),
            "logs" => return ok("panicked at start".to_owned()),
            "down" => {
                self.world.borrow_mut().containers.clear();
                self.world.borrow_mut().served = false;
                return ok(String::new());
            }
            "up" => {}
            other => panic!("compose {other}"),
        }
        let services = ["core-blue", "core-green", "edge-proxy", "ops-proxy", "cloudflared", "litestream", "bot"];
        for service in args.iter().filter(|a| services.contains(a)) {
            let digest = match *service {
                "core-blue" => format!("@{}", compose.env["CORE_BLUE_DIGEST"]),
                "core-green" => format!("@{}", compose.env["CORE_GREEN_DIGEST"]),
                "bot" => format!("@{}", compose.env["BOT_DIGEST"]),
                _ => compose.env["NGINX_PIN"].clone(),
            };
            let mut world = self.world.borrow_mut();
            let token = compose.env.get("TUNNEL_TOKEN").cloned().unwrap_or_default();
            let no_tunnel = *service == "cloudflared" && world.token.as_ref().is_some_and(|right| token != *right);
            let healthy = !no_tunnel && !world.broken_start.contains(digest.trim_start_matches('@'));
            world.log.push(format!("up {service}"));
            let keep = args.contains(&"--no-recreate");
            let hash = format!("{}{}", world.hash, compose.env["NGINX_PIN"]);
            let new = Container {
                name: format!("blance-{service}-1"),
                service: (*service).to_owned(),
                status: "running".to_owned(),
                health: if healthy { "healthy" } else { "unhealthy" }.to_owned(),
                started: Some(self.clock.now()),
                image: format!("x{digest}"),
                config_hash: if *service == "cloudflared" { format!("c{}", token.len()) } else { hash },
                published: if *service == "ops-proxy" { vec!["127.0.0.1:8082".to_owned()] } else { Vec::new() },
                ..Container::default()
            };
            let stays = keep && world.containers.contains_key(*service);
            match world.containers.get_mut(*service) {
                Some(old) if keep && old.running() && old.health == "stopping" => {
                    (old.status, old.health) = ("exited".to_owned(), String::new());
                    return Err(Trouble::new(format!("container blance-{service}-1 exited (0)")));
                }
                Some(old) if keep && old.running() => continue,
                Some(old) if keep => {
                    old.status = "running".to_owned();
                    old.health = new.health;
                }
                _ => {
                    world.containers.insert((*service).to_owned(), new);
                }
            }
            if service.starts_with("core-") && healthy && !self.path("data/blance.db").exists() {
                std::fs::write(self.path("data/blance.db"), "empty").unwrap();
            }
            if *service == "litestream" {
                if !stays {
                    world.copies_to = Some(compose.env["R2_BUCKET"].clone());
                }
                drop(world);
                let memory = self.path("litestream/blance.db/of");
                if !memory.exists() {
                    std::fs::create_dir_all(memory.parent().unwrap()).unwrap();
                    std::fs::write(memory, &compose.env["R2_BUCKET"]).unwrap();
                }
                self.copied();
            } else if *service == "edge-proxy" {
                world.old_worker = None;
                drop(world);
                let slot = self.upstream();
                self.world.borrow_mut().nginx = slot;
            } else if !healthy {
                return Err(Trouble::new(format!("container blance-{service}-1 is unhealthy")));
            }
        }
        self.customers_are_served("compose up");
        ok(String::new())
    }

    fn exec(&self, container: &str, args: &[&str], _: &BTreeMap<String, String>, _: Duration) -> Result<Output> {
        self.operation("docker exec")?;
        let output = match args {
            ["/blance-server", rest @ ..] => {
                let slot = if container.contains("blue") { Slot::Blue } else { Slot::Green };
                self.server(&self.digest(container), slot, rest)
            }
            ["nginx", "-t", ..] => Output::default(),
            ["nginx", .., "reload"] => {
                if container.contains("edge") {
                    let mut world = self.world.borrow_mut();
                    let new = self.upstream();
                    // Whoever was with a dead server got no answer before either.
                    let up = |slot: &Slot| world.containers.get(slot.service()).is_some_and(Container::healthy);
                    if let Some(old) = world.nginx.filter(|old| Some(*old) != new && up(old)) {
                        world.old_worker = Some((old, world.worker_life));
                    }
                    world.nginx = new;
                }
                Output::default()
            }
            ["litestream", "ltx", ..] => {
                let world = self.world.borrow();
                let states = world.copies_to.as_ref().and_then(|bucket| world.buckets.get(bucket));
                Output { out: table(states.map_or(&[], Vec::as_slice)).into_bytes(), ..Output::default() }
            }
            ["curl", .., url] => {
                let key = url.trim_start_matches("http://127.0.0.1:");
                let world = self.world.borrow();
                let other = if key == "8080/healthz" && world.firewall.is_empty() { 200 } else { 404 };
                let (status, body) = world.pages.get(key).cloned().unwrap_or((other, String::new()));
                let place = if status == 308 { body.as_str() } else { "" };
                let head = format!(
                    "HTTP/1.1 {status} x\r\nlocation: {place}\r\ncontent-security-policy: default-src 'self'\r\n\r\n{body}"
                );
                Output { out: head.into_bytes(), ..Output::default() }
            }
            other => panic!("exec {other:?}"),
        };
        self.customers_are_served(&format!("exec {args:?}"));
        Ok(output)
    }

    fn once(&self, once: &Once) -> Result<Output> {
        self.operation("docker run")?;
        if once.image.starts_with("litestream/") {
            return Ok(self.litestream(once));
        }
        let data = || once.mounts.iter().find(|(_, to, _)| to == "/data").unwrap().0.join("blance.db");
        let args: Vec<&str> = once.args.iter().map(String::as_str).collect();
        if let ["doctor", ..] | ["after-restore", ..] = args.as_slice()
            && let Some((word, key)) = &self.world.borrow().seal
            && std::fs::read_to_string(data()).unwrap().contains(word)
        {
            let settings = once.mounts.iter().find(|(_, to, _)| to == "/run/secrets/core.env").unwrap();
            if !std::fs::read_to_string(&settings.0).unwrap().contains(key) {
                let err = "The master key does not fit this database.".to_owned();
                return Ok(Output { code: 1, err, ..Output::default() });
            }
        }
        let text = match args.as_slice() {
            ["check-config"] | ["-t", ..] => String::new(),
            ["migrate", "--dry-run"] => String::new(),
            ["doctor", "--json"] => {
                let text = std::fs::read_to_string(data()).unwrap();
                let (whole, good) = (!text.contains("broken"), !text.contains("fault") && !text.contains("broken"));
                let head = self.world.borrow().audit.last().cloned();
                serde_json::json!({ "ok": good, "whole": whole, "problems": ["the sums differ"], "audit_head": head })
                    .to_string()
            }
            ["after-restore", "nobody"] => {
                let err = "Name an owner who can sign in. In this copy that is budi.".to_owned();
                return Ok(Output { code: 1, err, ..Output::default() });
            }
            ["after-restore", operator] => {
                let text = std::fs::read_to_string(data()).unwrap();
                std::fs::write(data(), format!("{text} cleaned for {operator}")).unwrap();
                String::new()
            }
            ["--silent", ..] => "403".to_owned(),
            ["audit", "verify", "--head", head] => {
                assert!(self.world.borrow().audit.iter().any(|known| known == head), "lines are missing");
                String::new()
            }
            ["backup-into", target] => {
                std::fs::copy(data(), data().with_file_name(target.trim_start_matches("/data/"))).unwrap();
                String::new()
            }
            other => panic!("run {other:?}"),
        };
        Ok(Output { out: text.into_bytes(), ..Output::default() })
    }

    fn has_image(&self, image: &str) -> Result<bool> {
        Ok(self.world.borrow().images.contains(image))
    }

    fn pull(&self, image: &str) -> Result<()> {
        self.operation("docker pull")?;
        self.world.borrow_mut().images.insert(image.to_owned());
        Ok(())
    }

    fn copy_out(&self, image: &str, path: &str, to: &Path) -> Result<()> {
        self.operation("docker cp")?;
        let hex = &image[image.len() - 4..];
        let mut tar = tar::Builder::new(Vec::new());
        let files: &[(&str, u32)] = if path == "/kit" {
            &[
                ("kit/compose/compose.yml", 0o644),
                ("kit/compose/litestream.yml", 0o644),
                ("kit/compose/edge/nginx.conf", 0o644),
                ("kit/compose/edge/parts/limits.conf", 0o644),
                ("kit/compose/ops/nginx.conf", 0o644),
                ("kit/systemd/blance-watch.timer", 0o644),
                ("kit/host/bootstrap.sh", 0o755),
                ("kit/Makefile", 0o644),
            ]
        } else {
            &[("blancectl", 0o555)]
        };
        for (name, mode) in files {
            let text = format!("{name} of {hex}");
            let mut header = tar::Header::new_gnu();
            header.set_size(text.len() as u64);
            header.set_mode(*mode);
            tar.append_data(&mut header, name, text.as_bytes()).unwrap();
        }
        std::fs::write(to, tar.into_inner().unwrap()).unwrap();
        Ok(())
    }

    fn signal(&self, container: &str, signal: &str) -> Result<()> {
        self.operation("docker kill")?;
        assert_eq!(signal, "TERM");
        let mut world = self.world.borrow_mut();
        world.log.push(format!("term {container}"));
        // It still runs and finishes its requests; it takes no new ones, so nobody may be sent there.
        let found = world.containers.values_mut().find(|c| c.name == container).unwrap();
        found.health = "stopping".to_owned();
        drop(world);
        self.customers_are_served("TERM");
        Ok(())
    }

    fn stop(&self, container: &str, _: Duration) -> Result<()> {
        if matches!(self.fuse.get(), Fuse::KillAt(n) if n == self.count.get() + 1) {
            // Docker has the order and carries it out, whatever becomes of the program that gave it.
            let mut world = self.world.borrow_mut();
            world.slow_stop = u32::MAX;
            world.containers.values_mut().find(|c| c.name == container).unwrap().health = "stopping".to_owned();
        }
        self.operation("docker stop")?;
        let mut world = self.world.borrow_mut();
        world.log.push(format!("stop {container}"));
        let found = world.containers.values_mut().find(|c| c.name == container).unwrap();
        found.status = "exited".to_owned();
        drop(world);
        if container.contains("core-") {
            // A server that stops in order leaves one file.
            let wal = self.read("data/blance.db-wal");
            if !wal.is_empty() {
                std::fs::write(self.path("data/blance.db"), format!("{}, {wal}", self.read("data/blance.db"))).unwrap();
            }
            for name in ["data/blance.db-wal", "data/blance.db-shm"] {
                let _ = std::fs::remove_file(self.path(name));
            }
        }
        self.customers_are_served("stop");
        Ok(())
    }

    fn restart(&self, container: &str) -> Result<()> {
        self.world.borrow_mut().log.push(format!("restart {container}"));
        Ok(())
    }

    fn programs(&self, container: &str) -> Result<Vec<String>> {
        self.operation("docker top")?;
        let mut world = self.world.borrow_mut();
        let mut lines = vec!["nginx: master process nginx".to_owned(), "nginx: worker process".to_owned()];
        if container.contains("edge") {
            world.old_worker = world.old_worker.and_then(|(slot, looks)| Some((slot, looks.checked_sub(1)?)));
            if world.old_worker.is_some() {
                lines.push("nginx: worker process is shutting down".to_owned());
            }
        }
        Ok(lines)
    }

    fn memory(&self, _: &str) -> Result<f64> {
        Ok(12.5)
    }

    fn remove(&self, container: &str) -> Result<()> {
        self.operation("docker rm")?;
        self.world.borrow_mut().containers.retain(|_, c| c.name != container);
        self.customers_are_served("rm");
        Ok(())
    }

    fn remove_image(&self, image: &str) -> Result<()> {
        self.world.borrow_mut().images.remove(image);
        Ok(())
    }
}

const DISK: Disk = Disk { owners: false };

/// The real file system in the temporary folder, with a fuse before each change.
impl Files for Sim {
    fn read(&self, path: &Path) -> Result<Option<Vec<u8>>> {
        DISK.read(path)
    }
    fn write(&self, path: &Path, bytes: &[u8], own: Own) -> Result<()> {
        self.operation("write")?;
        DISK.write(path, bytes, own)
    }
    fn folder(&self, path: &Path, own: Own) -> Result<()> {
        DISK.folder(path, Own { mode: own.mode | 0o700, ..own })
    }
    fn own(&self, path: &Path, own: Own) -> Result<()> {
        DISK.own(path, own)
    }
    fn rename(&self, from: &Path, to: &Path) -> Result<()> {
        self.operation("rename")?;
        self.not_under_litestream(from);
        self.not_under_litestream(to);
        DISK.rename(from, to)
    }
    fn remove(&self, path: &Path) -> Result<()> {
        self.operation("remove")?;
        if path.exists() {
            self.not_under_litestream(path);
        }
        DISK.remove(path)
    }
    fn list(&self, folder: &Path) -> Result<Vec<Entry>> {
        DISK.list(folder)
    }
    fn meta(&self, path: &Path) -> Result<Option<Meta>> {
        DISK.meta(path)
    }
    fn space(&self, _: &Path) -> Result<Space> {
        Ok(Space { total: 100_000_000_000, free: 60_000_000_000 })
    }
    fn tail(&self, path: &Path, most: u64) -> Result<String> {
        DISK.tail(path, most)
    }
    fn unpack(&self, tar: &Path, to: &Path) -> Result<()> {
        self.operation("unpack")?;
        DISK.unpack(tar, to)
    }
}

/// Programs such as `tailscale` are not there.
impl Runner for Sim {
    fn run(&self, call: &Call) -> Result<Output> {
        if call.program == "blance-firewall" {
            let err = self.world.borrow().firewall.clone();
            return Ok(Output { code: i32::from(!err.is_empty()), err, ..Output::default() });
        }
        Err(Trouble::new(format!("{} is not installed", call.program)))
    }
    fn attach(&self, call: &Call) -> Result<i32> {
        self.run(call).map(|output| output.code)
    }
}
