//! One machine as the owner has it: Ubuntu with its own systemd and its own Docker, an empty `/opt/blance`, the unchanged
//! `blancectl`, the real names and addresses. It lives in one privileged container, so nothing of it touches this computer.

use std::cell::{Cell, RefCell};
use std::io::Write as _;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::images::{Images, NGINX, OTHER_NGINX, REGISTRY, Server, UBUNTU, blancectl, build, program, root};

/// Where the releases of a machine are, and nothing else.
pub const IMAGE: &str = "127.0.0.1:5000/shop/blance";

/// Runs a program that must work, and returns what it says.
pub fn sh(program: &str, args: &[&str]) -> String {
    let output = Command::new(program).args(args).output().unwrap();
    assert!(
        output.status.success(),
        "{program} {args:?}: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// What a command on the machine left behind.
#[derive(Debug)]
pub struct Said {
    pub code: i32,
    pub text: String,
    pub took: Duration,
}

impl Said {
    fn new(output: &Output, begin: Instant) -> Self {
        let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        Self { code: output.status.code().unwrap_or(-1), text: text.trim().to_owned(), took: begin.elapsed() }
    }

    #[track_caller]
    pub fn good(self) -> Self {
        assert_eq!(self.code, 0, "{}", self.text);
        self
    }

    #[track_caller]
    pub fn bad(self, part: &str) -> Self {
        assert_eq!(self.code, 1, "{}", self.text);
        assert!(self.text.contains(part), "\"{part}\" is not in:\n{}", self.text);
        self
    }
}

/// A command that still runs.
pub struct Running(Child, Instant);

impl Running {
    pub fn end(self) -> Said {
        let output = self.0.wait_with_output().unwrap();
        Said::new(&output, self.1)
    }
}

/// Customers who ask all the time.
pub struct Customers(Child);

impl Customers {
    /// Waits until their last answers have ended, and returns what was counted.
    pub fn stop(mut self) -> Value {
        let _ = self.0.stdin.take().unwrap().write_all(b"stop\n");
        let output = self.0.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}{}", String::from_utf8_lossy(&output.stderr)))
    }
}

/// Every request was answered, and every stream came whole.
#[track_caller]
pub fn no_loss(count: &Value) {
    eprintln!(
        "   {} good, {} failed, {} streams whole, {} cut, slowest {} ms, nobody answered for {} ms",
        count["good"],
        count["bad"],
        count["streams_whole"],
        count["streams_cut"],
        count["slowest_ms"],
        count["silence_ms"]
    );
    assert!(count["bad"] == 0 && count["streams_cut"] == 0 && count["good"].as_u64() > Some(100), "{count:#}");
}

/// How a release differs from the good one.
#[derive(Clone, Copy, Default)]
pub struct Change<'a> {
    /// `LIVE_MOOD` of the server.
    pub mood: &'a str,
    /// Files below `/kit` of the image: place, text to find, text to put there.
    pub kit: &'a [(&'a str, &'a str, &'a str)],
    /// Words in the test build of the server, for example in its style sheet, and others of the same length.
    pub words: Option<(&'a str, &'a str)>,
}

pub struct Machine {
    pub name: String,
    pub images: Images,
    signer: minisign::KeyPair,
    pub private: String,
    /// An API key of the real server, for the customers. Empty: the stand-in is asked.
    pub key: String,
    /// Settings that only test builds take, and that `blancectl` would refuse: they are written into every release.
    pub hidden: Vec<(&'static str, String)>,
    number: Cell<u64>,
    /// What rounds found. A machine takes a minute to build, so one fault does not end the look at everything else.
    faults: RefCell<Vec<String>>,
}

impl Drop for Machine {
    fn drop(&mut self) {
        if std::env::var("LIVE_KEEP").is_ok() {
            eprintln!("the machine stays: docker exec -it {} bash", self.name);
        } else {
            // The disk first, or its loop device stays busy.
            self.run("systemctl stop docker docker.socket containerd; umount -l /opt/blance");
            remove(&self.name);
        }
    }
}

fn remove(name: &str) {
    let _ = Command::new("docker").args(["rm", "--force", "--volumes", name]).output();
    let _ = Command::new("docker").args(["volume", "rm", &format!("{name}-images")]).output();
    let _ = Command::new("docker").args(["network", "rm", name]).output();
}

impl Machine {
    /// A machine after `bootstrap.sh`: Docker runs, the settings are written, nothing was deployed. `/opt/blance` has a disk of
    /// its own, or a full disk of this computer would be a full disk of the machine.
    pub fn new(name: &str, number: u8, server: Server) -> Self {
        let images = build(server);
        // `LIVE_LANE=1` to 9: the same tests a second time beside the first ones, to see whether they always end alike.
        let lane = std::env::var("LIVE_LANE").ok().and_then(|lane| lane.parse().ok()).unwrap_or(0);
        let (name, net) = (format!("blance-live-{name}-{lane}"), number + 24 * lane);
        remove(&name);
        sh("docker", &["network", "create", "--subnet", &format!("172.31.{net}.0/24"), &name]);
        let volume = format!("{name}-images:/var/lib/containerd");
        let args = [
            "run",
            "--detach",
            "--name",
            &name,
            "--hostname",
            "box",
            "--privileged",
            "--cgroupns",
            "private",
            "--network",
            &name,
            "--tmpfs",
            "/run",
            "--tmpfs",
            "/run/lock",
            "--tmpfs",
            "/tmp",
            "--stop-signal",
            "SIGRTMIN+3",
            "--env",
            "container=docker",
            "--volume",
            "/usr:/usr:ro",
            "--volume",
            "/etc/alternatives:/etc/alternatives:ro",
            "--volume",
            &volume,
            // Not a tmpfs: what is installed there must survive a restart of the machine.
            "--volume",
            "/usr/local/sbin",
            "--volume",
            "/var/lib/docker",
            "--volume",
            "/opt",
            UBUNTU,
            "/usr/lib/systemd/systemd",
        ];
        sh("docker", &args);
        let (private, public) = blance_ctl::backup::key::new_pair();
        let machine = Self {
            name,
            images,
            signer: minisign::KeyPair::generate_unencrypted_keypair().unwrap(),
            private: private.expose().clone(),
            key: String::new(),
            hidden: Vec::new(),
            number: Cell::new(100),
            faults: RefCell::default(),
        };
        machine.furnish();
        machine.settings(&public, &[]);
        machine
    }

    /// One question to the machine. A fault is written down, and the next round follows; [`Machine::end`] fails then.
    pub fn round(&self, name: &str, ask: impl FnOnce()) {
        let begin = Instant::now();
        eprintln!("-- {name}");
        if let Err(why) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(ask)) {
            let why = why
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| why.downcast_ref::<&str>().map(|text| (*text).to_owned()));
            self.faults.borrow_mut().push(format!("## {name}\n{}", why.unwrap_or_default()));
            eprintln!("   FAULT");
        }
        eprintln!("   {} s", begin.elapsed().as_secs());
    }

    /// Writes a fault down and goes on.
    pub fn fault(&self, what: String) {
        eprintln!("   FAULT: {what}");
        self.faults.borrow_mut().push(what);
    }

    pub fn end(self) {
        self.no_faults();
    }

    /// Fails when a round has found something.
    #[track_caller]
    pub fn no_faults(&self) {
        let faults = self.faults.borrow().join("\n\n");
        assert!(faults.is_empty(), "{faults}");
    }

    fn furnish(&self) {
        self.until("systemd", 60, || self.run("systemctl is-system-running").text != "starting");
        // Mostly a hole: it takes only what is written into it.
        self.run("truncate -s 8G /opt/disk && mkfs.ext4 -q -m 0 /opt/disk && mkdir /opt/blance && echo '/opt/disk /opt/blance ext4 loop 0 0' >> /etc/fstab").good();
        // Two machines that begin together reach for the same free loop device, and one of them has to look again.
        self.until("the disk", 60, || self.run("mount /opt/blance").code == 0);
        self.write(
            "/etc/ssl/certs/ca-certificates.crt",
            &std::fs::read(self.images.certificates.join("ca.pem")).unwrap(),
        );
        // As bootstrap.sh writes it. The image store is the usual one of the Docker that it installs; an older one, as on GitHub's
        // machines, forgets the digest of an image that was loaded, and would fetch it from the internet.
        self.write(
            "/etc/docker/daemon.json",
            br#"{"features": {"containerd-snapshotter": true}, "live-restore": true, "userland-proxy": true, "log-driver": "local", "log-opts": {"max-size": "20m", "max-file": "5"}}"#,
        );
        self.write("/usr/local/sbin/tailscale", include_bytes!("tailscale.sh"));
        self.run("chmod 755 /usr/local/sbin/tailscale; groupadd docker; systemctl enable --now docker").good();
        for image in [NGINX, OTHER_NGINX, REGISTRY, &self.images.release, &self.images.tunnel] {
            self.load_image(image);
        }
        self.run(&format!("docker tag {} cloudflare/cloudflared:live", self.images.tunnel)).good();
        self.run(&format!("docker run -d --name registry --restart always -p 127.0.0.1:5000:5000 {REGISTRY}")).good();
        self.write("/usr/local/sbin/blancectl", &std::fs::read(blancectl()).unwrap());
        self.write("/usr/local/sbin/model-maker", &std::fs::read(program()).unwrap());
        self.run("chmod 755 /usr/local/sbin/blancectl /usr/local/sbin/model-maker; mkdir -p /opt/blance/systemd /opt/blance/rclone").good();
        for folder in ["systemd", "host"] {
            for file in std::fs::read_dir(root().join("deploy").join(folder)).unwrap() {
                let file = file.unwrap();
                let name = file.file_name().into_string().unwrap();
                self.write(&format!("/opt/blance/{folder}/{name}"), &std::fs::read(file.path()).unwrap());
            }
        }
        let firewall = "chmod 755 /opt/blance/host/*; ln -s /opt/blance/host/blance-firewall /usr/local/sbin/ && blance-firewall apply";
        self.run(firewall).good();
    }

    /// Gives the machine an image that this computer has, or fetches it here first.
    pub fn load_image(&self, image: &str) {
        if !crate::images::here(image) {
            sh("docker", &["pull", "-q", image]);
        }
        let mut save = Command::new("docker").args(["save", image]).stdout(Stdio::piped()).spawn().unwrap();
        let load = Command::new("docker")
            .args(["exec", "-i", &self.name, "docker", "load", "-q"])
            .stdin(save.stdout.take().unwrap())
            .output()
            .unwrap();
        assert!(save.wait().unwrap().success() && load.status.success(), "{}", String::from_utf8_lossy(&load.stderr));
    }

    /// Writes `.env`. `more` replaces lines or adds some.
    pub fn settings(&self, backup_key: &str, more: &[(&str, &str)]) {
        let digest =
            |image: &str| self.run(&format!("docker image inspect --format '{{{{.Id}}}}' {image}")).good().text;
        let master = data_encoding::BASE64.encode(&[1; 32]);
        let nginx = format!("1.30.9-alpine@{}", digest(NGINX));
        let tunnel = format!("live@{}", digest("cloudflare/cloudflared:live"));
        let master = format!("1:{master}");
        let signer = self.signer.pk.to_base64();
        let mut lines = vec![
            ("SITE_URL", "https://shop.test"),
            ("API_URL", "https://api.shop.test"),
            ("OPS_URL", "https://box.tail1.ts.net:8443"),
            ("CORE_MASTER_KEYS", &master),
            ("TUNNEL_TOKEN", "eyJhIjoiMSIsInQiOiIyIiwicyI6InR1bm5lbC1zZWNyZXQifQ=="),
            ("CORE_IMAGE", IMAGE),
            ("NGINX_PIN", &nginx),
            ("CLOUDFLARED_PIN", &tunnel),
            ("RELEASE_PUBLIC_KEY", &signer),
            ("BACKUP_AGE_RECIPIENT", backup_key),
            ("VERIFY_API_KEY", "k"),
            ("VERIFY_MODEL", "small"),
        ];
        lines.retain(|(name, _)| !more.iter().any(|(other, _)| other == name));
        lines.extend(more);
        let text: String = lines.iter().map(|(name, value)| format!("{name}={value}\n")).collect();
        self.write("/opt/blance/.env", text.as_bytes());
        self.run("chmod 400 /opt/blance/.env").good();
    }

    /// Replaces one line of `.env`.
    pub fn set(&self, name: &str, value: &str) {
        self.run(&format!("sed -i '/^{name}=/d' /opt/blance/.env && echo '{name}={value}' >> /opt/blance/.env")).good();
    }

    /// `label@sha256:…` of an image that the machine has.
    pub fn pin(&self, image: &str) -> String {
        let digest = self.run(&format!("docker image inspect --format '{{{{.Id}}}}' {image}")).good().text;
        format!("{}@{digest}", image.rsplit(':').next().unwrap())
    }

    pub fn write(&self, path: &str, bytes: &[u8]) {
        let mut child = Command::new("docker")
            .args(["exec", "-i", &self.name, "sh", "-c", &format!("mkdir -p \"$(dirname {path})\" && cat > {path}")])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(bytes).unwrap();
        assert!(child.wait().unwrap().success(), "{path}");
    }

    /// A line for the shell of the machine.
    pub fn run(&self, line: &str) -> Said {
        self.begin(line).end()
    }

    pub fn begin(&self, line: &str) -> Running {
        let child = Command::new("docker")
            .args(["exec", &self.name, "bash", "-c", line])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        Running(child, Instant::now())
    }

    /// The whole machine starts again, as after a loss of power.
    pub fn reboot(&self) {
        sh("docker", &["kill", &self.name]);
        sh("docker", &["start", &self.name]);
        self.until("systemd", 120, || self.run("systemctl is-system-running").text != "starting");
        self.until("Docker", 120, || self.run("docker ps").code == 0);
    }

    /// `blancectl <line>`
    pub fn ctl(&self, line: &str) -> Said {
        self.run(&format!("blancectl {line}"))
    }

    pub fn until(&self, what: &str, seconds: u64, check: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(seconds);
        while !check() {
            assert!(Instant::now() < end, "waited {seconds} s for: {what}\n{}", self.ctl("status").text);
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// Builds a release from the good one and pushes it. Returns its digest. It has no signed file yet.
    pub fn unsigned(&self, change: &Change<'_>) -> String {
        let number = self.number.get() + 1;
        self.number.set(number);
        let folder = format!("/tmp/release-{number}");
        let mut dockerfile =
            format!("FROM {}\nENV LIVE_MOOD=\"{}\" LIVE_NUMBER={number}\n", self.images.release, change.mood);
        for (n, (place, from, to)) in change.kit.iter().enumerate() {
            let text = std::fs::read_to_string(root().join("deploy").join(place)).unwrap();
            assert!(text.contains(from), "{place} has no {from}");
            self.write(&format!("{folder}/{n}"), text.replace(from, to).as_bytes());
            dockerfile.push_str(&format!("COPY {n} /kit/{place}\n"));
        }
        if !self.hidden.is_empty() {
            let lines: String = self.hidden.iter().map(|(name, value)| format!("{name}='{value}'\n")).collect();
            dockerfile.push_str(&format!("ENV LIVE_SETTINGS={}\n", data_encoding::HEXLOWER.encode(lines.as_bytes())));
        }
        if let Some((from, to)) = change.words {
            assert_eq!(from.len(), to.len());
            let mut program = std::fs::read(self.images.testing.as_ref().expect("a test build")).unwrap();
            let at: Vec<usize> =
                (0..=program.len() - from.len()).filter(|at| program[*at..].starts_with(from.as_bytes())).collect();
            assert_eq!(at.len(), 1, "{from} is there so many times");
            program[at[0]..at[0] + to.len()].copy_from_slice(to.as_bytes());
            self.write(&format!("{folder}/server.real"), &program);
            dockerfile.push_str("COPY --chmod=0555 server.real /blance-server.real\n");
        }
        self.write(&format!("{folder}/Dockerfile"), dockerfile.as_bytes());
        self.push(&folder, &format!("main-{number}"))
    }

    fn push(&self, folder: &str, tag: &str) -> String {
        self.run(&format!(
            "docker build -q --provenance=false -t {IMAGE}:{tag} {folder} && docker push -q {IMAGE}:{tag} >/dev/null"
        ))
        .good();
        let digest = self.run(&format!("docker image inspect --format '{{{{.Id}}}}' {IMAGE}:{tag}")).good().text;
        // The machine must fetch it, as a real one does.
        self.run(&format!("docker image rm -f {IMAGE}:{tag}")).good();
        digest
    }

    /// Pushes the signed file about an image, as the job `sign` does.
    pub fn sign(&self, digest: &str, sequence: u64) {
        self.sign_with(&self.signer, digest, sequence);
    }

    pub fn sign_with(&self, signer: &minisign::KeyPair, digest: &str, sequence: u64) {
        let file = serde_json::json!({ "digest": digest, "sequence": sequence, "image": IMAGE, "version": "0.1.0", "commit": "c0ffee", "at": "2026-12-23T07:00:00Z" }).to_string();
        let signature = minisign::sign(Some(&signer.pk), &signer.sk, std::io::Cursor::new(&file), None, None)
            .unwrap()
            .into_string();
        self.push_file(&file, &signature, sequence);
    }

    pub fn push_file(&self, file: &str, signature: &str, sequence: u64) {
        let folder = format!("/tmp/signed-{sequence}");
        self.write(&format!("{folder}/release.json"), file.as_bytes());
        self.write(&format!("{folder}/release.json.minisig"), signature.as_bytes());
        self.write(&format!("{folder}/Dockerfile"), b"FROM scratch\nCOPY release.json release.json.minisig /\n");
        self.push(&folder, &format!("release-{sequence}"));
    }

    /// A complete release: built, pushed, signed with the next number.
    pub fn release(&self, change: &Change<'_>) -> String {
        let digest = self.unsigned(change);
        self.sign(&digest, self.number.get());
        digest
    }

    pub fn good_release(&self) -> String {
        self.release(&Change::default())
    }

    /// Like a new machine with one good release live, and names that lead to the tunnel.
    pub fn first_deploy(&self) -> String {
        let digest = self.good_release();
        self.ctl("init").good();
        self.ctl(&format!("deploy {digest} --watch 5")).good();
        self.names();
        digest
    }

    /// What the names of the website mean on this machine: the public end of the tunnel.
    pub fn names(&self) {
        let address = self.run("docker inspect --format '{{.NetworkSettings.Networks.blance_tunnel_egress.IPAddress}}' blance-cloudflared-1").good().text;
        self.run(&format!("sed '/shop.test/d' /etc/hosts > /tmp/hosts && echo '{address} shop.test api.shop.test' >> /tmp/hosts && cat /tmp/hosts > /etc/hosts")).good();
    }

    /// The timers look after the machine every minute, as in real life. Off for a test that wants to see each step.
    pub fn no_timers(&self) {
        self.run("systemctl stop blance-watch.timer blance-backup.timer blance-drill.timer").good();
    }

    pub fn customers(&self, workers: u32, streams: u32) -> Customers {
        self.customers_with(workers, streams, 20)
    }

    /// The same with streamed answers of so many seconds.
    pub fn customers_with(&self, workers: u32, streams: u32, seconds: u32) -> Customers {
        self.load(&format!("-e LIVE_KEY={} -e LIVE_STREAM={seconds}", self.key), workers, streams)
    }

    /// People who load one page of the website all the time. For a server that has no model to ask.
    pub fn visitors(&self, workers: u32, page: &str) -> Customers {
        self.load(&format!("-e LIVE_PAGE={page}"), workers, 0)
    }

    fn load(&self, wish: &str, workers: u32, streams: u32) -> Customers {
        let line = format!("docker exec -i {wish} blance-cloudflared-1 cloudflared load {workers} {streams} 7200");
        let child = Command::new("docker")
            .args(["exec", "-i", &self.name, "bash", "-c", &line])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_secs(2));
        Customers(child)
    }

    pub fn state(&self) -> Value {
        serde_json::from_str(&self.run("cat /opt/blance/state.json").text).unwrap_or_default()
    }

    /// Slot and digest that `state.json` calls live.
    pub fn live(&self) -> (String, String) {
        let state = self.state();
        let slot = state["live"].as_str().unwrap_or_default().to_owned();
        let digest = state[&slot]["digest"].as_str().unwrap_or_default().to_owned();
        (slot, digest)
    }

    /// Runs `blancectl <line>`, ends it with `kill -9` as soon as `state.json` names this step, and says whether it got that far.
    pub fn killed_at(&self, line: &str, step: &str) -> bool {
        let script = format!(
            "blancectl {line} > /tmp/killed.log 2>&1 & job=$!
             while kill -0 $job 2>/dev/null; do
                 if grep -qE '\"step\": ?\"{step}\"' /opt/blance/state.json 2>/dev/null; then kill -9 $job; echo caught; break; fi
             done; wait $job 2>/dev/null; true"
        );
        self.run(&script).text.contains("caught")
    }

    /// The model maker that the real server asks, and a database with a customer in it. Before the first deploy.
    pub fn furnish_model(&mut self, seeded: crate::seed::Seeded) {
        self.write("/opt/blance/data/blance.db", &seeded.database);
        self.run("chown -R 10001:10001 /opt/blance/data && chmod 700 /opt/blance/data").good();
        self.model_maker();
        self.set("VERIFY_API_KEY", &seeded.key);
        self.set("VERIFY_MODEL", "small-1");
        self.key = seeded.key;
    }

    /// The model maker alone, for a machine whose database comes later.
    pub fn model_maker(&self) {
        self.run("systemd-run --unit=model-maker --property=Restart=always /usr/local/sbin/model-maker 0.0.0.0:9999")
            .good();
        // Our firewall lets no container reach the machine itself, and here the model maker lives on it.
        self.run("iptables -I BLANCE-IN 1 -p tcp --dport 9999 -j ACCEPT").good();
    }

    /// The slot whose server really answers customers.
    pub fn answers(&self) -> String {
        self.run("docker exec blance-edge-proxy-1 curl -s -X POST -H 'Host: api.shop.test' -d \"look-$RANDOM$RANDOM$RANDOM\" http://127.0.0.1/v1/do").text
    }

    pub fn status_of(&self, port: u16, path: &str) -> String {
        self.run(&format!("docker exec blance-edge-proxy-1 curl -s -o /dev/null -w '%{{http_code}}' -H \"Host: $([ {port} = 80 ] && echo api.shop.test || echo shop.test)\" http://127.0.0.1:{port}{path}")).text
    }

    /// What the live server counts in its database.
    pub fn numbers(&self) -> Value {
        let (slot, _) = self.live();
        serde_json::from_str(&self.run(&format!("docker exec blance-core-{slot}-1 /blance-server numbers")).good().text)
            .unwrap()
    }

    /// Names and states of the server containers.
    pub fn servers(&self) -> String {
        self.run("docker ps -a --filter name=blance-core --format '{{.Names}} {{.State}}' | sort").text
    }

    /// The same as [`Machine::whole`] for the real server, which does not tell customers its slot.
    #[track_caller]
    pub fn whole_real(&self) {
        let at = self.run("grep -o '172[0-9.]*' /opt/blance/compose/edge/live/upstream.conf").text;
        self.agrees(if at.ends_with(".11") { "blue" } else { "green" });
        assert_eq!(self.status_of(8080, "/login"), "200");
        let doctor = self.ctl("server doctor");
        assert_eq!(doctor.code, 0, "{}", doctor.text);
    }

    /// `state.json`, nginx, containers and jobs agree, and one server answers.
    #[track_caller]
    pub fn whole(&self) {
        self.agrees(&self.answers());
    }

    #[track_caller]
    fn agrees(&self, answers: &str) {
        let state = self.state();
        let (slot, digest) = self.live();
        let told = format!("{}\n{}\n{state:#}", self.ctl("status").text, self.servers());
        assert!(state["run"].is_null(), "a deploy has not ended\n{told}");
        assert_eq!(answers, slot, "nginx sends customers elsewhere\n{told}");
        let image = self.run(&format!("docker inspect --format '{{{{.Config.Image}}}}' blance-core-{slot}-1")).text;
        assert!(image.ends_with(&digest), "{image} runs, not {digest}\n{told}");
        let facts = self.run(&format!("docker exec blance-core-{slot}-1 /blance-server probe facts")).text;
        assert!(facts.contains(&format!("\"active_slot\":\"{slot}\"")), "{facts}\n{told}");
        let other = if slot == "blue" { "green" } else { "blue" };
        if self.servers().contains(&format!("core-{other}-1 running")) {
            assert_eq!(state["draining"]["slot"], other, "a second server runs and nobody will stop it\n{told}");
        }
    }
}
