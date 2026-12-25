//! The real thing: real Docker, the real Compose file and nginx files of `deploy/`, a stand-in for the server, customers
//! who ask all the time. Skipped with a message where Docker or the files are missing; with CI=true that is a failure.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test may stop at the first surprise")]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use blance_common::Secret;
use blance_ctl::backup::{self, key, restore};
use blance_ctl::ctl::Ctl;
use blance_ctl::deploy::drive::{deploy, rollback};
use blance_ctl::deploy::machine::{Kind, Order};
use blance_ctl::docker::Cli;
use blance_ctl::files::Disk;
use blance_ctl::http::Client;
use blance_ctl::layout::Layout;
use blance_ctl::machine;
use blance_ctl::process::System;
use blance_ctl::release::registry::Registry;
use blance_ctl::release::{FILE, Release, SIGNATURE};
use blance_ctl::say::Kept;
use blance_ctl::time::RealTime;
use blance_ctl::verify::{self, Scope};

const PROJECT: &str = "blancectl-test";
const NGINX: &str = "1.30.9-alpine";
const OTHER_NGINX: &str = "stable-alpine";
const OPS_PORT: u16 = 18_082;

fn sh(program: &str, args: &[&str]) -> String {
    let output = Command::new(program).args(args).output().unwrap();
    assert!(output.status.success(), "{program} {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// The folder `deploy/`, or the reason why the test cannot run.
fn kit() -> Result<PathBuf, String> {
    let folder = std::env::var("BLANCE_KIT")
        .map_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy"), PathBuf::from);
    if !folder.join("compose/compose.yml").exists() {
        return Err(format!("{} has no compose/compose.yml", folder.display()));
    }
    let docker = Command::new("docker").args(["info", "--format", "{{json .DriverStatus}}"]).output();
    match docker {
        Ok(output) if output.status.success() => {
            // Local images have a digest only in this image store.
            let text = String::from_utf8_lossy(&output.stdout).into_owned();
            if text.contains("containerd") {
                Ok(folder)
            } else {
                Err("Docker has no containerd image store".to_owned())
            }
        }
        _ => Err("Docker does not answer".to_owned()),
    }
}

fn or_skip<T>(found: Result<T, String>) -> Option<T> {
    match found {
        Ok(found) => Some(found),
        Err(why) => {
            assert!(std::env::var("CI").is_err(), "this test must run in CI: {why}");
            eprintln!("SKIPPED: {why}");
            None
        }
    }
}

/// The first two numbers of a range that no other test uses at this moment.
fn free_range() -> String {
    let ids = sh("docker", &["network", "ls", "-q"]);
    let mut args = vec!["network", "inspect", "--format", "{{range .IPAM.Config}}{{.Subnet}} {{end}}"];
    args.extend(ids.lines());
    let used = sh("docker", &args);
    let range = ["172.31", "172.29", "172.28", "172.27"].into_iter().find(|net| !used.contains(&format!("{net}.")));
    range.expect("a free range of addresses").to_owned()
}

struct Machine {
    sequence: std::cell::Cell<u64>,
    net: String,
    dir: tempfile::TempDir,
    signer: minisign::KeyPair,
    private: Secret<String>,
    digests: BTreeMap<&'static str, String>,
    say: Kept,
}

impl Drop for Machine {
    fn drop(&mut self) {
        clean();
    }
}

/// Removes everything with our name, also what an interrupted run left.
fn clean() {
    let label = format!("label=com.docker.compose.project={PROJECT}");
    for (list, remove) in
        [(["ps", "-aq", "--filter", &label], ["rm", "-f"]), (["network", "ls", "-q", "--filter"], ["network", "rm"])]
    {
        let mut args = list.to_vec();
        if list[0] == "network" {
            args.push(&label);
        }
        for id in sh("docker", &args).lines() {
            let _ = Command::new("docker").args(remove).arg(id).output();
        }
    }
    let _ = Command::new("docker").args(["rm", "-f", "blancectl-test-registry"]).output();
    for tag in ["good1", "good2", "exit", "errors", "note"] {
        let _ = Command::new("docker").args(["image", "rm", "-f", &format!("blancectl-test/server:{tag}")]).output();
    }
}

impl Machine {
    fn new(kit: &Path) -> Self {
        clean();
        let (private, _) = key::new_pair();
        let net = free_range();
        let machine = Self {
            sequence: std::cell::Cell::default(),
            dir: tempfile::tempdir().unwrap(),
            signer: minisign::KeyPair::generate_unencrypted_keypair().unwrap(),
            private,
            digests: build(kit, &net),
            net,
            say: Kept::default(),
        };
        machine.settings(NGINX);
        machine::folders(&machine.ctl()).unwrap();
        machine
    }

    fn settings(&self, nginx: &str) {
        let master = data_encoding::BASE64.encode(&[7; 32]);
        let nginx = pin(&format!("nginx:{nginx}"), nginx);
        // Fetched and never started: the Compose file of this test has another program in its place.
        let cloudflared = pin("cloudflare/cloudflared:2026.12.0", "2026.12.0");
        let backup_key = key::Private::parse(&self.private).unwrap().public;
        let text = format!(
            "SITE_URL=https://shop.test\nAPI_URL=https://api.shop.test\nOPS_URL=https://box.ts.net:8443\n\
             CORE_MASTER_KEYS=1:{master}\nTUNNEL_TOKEN=eyJhIjoiMSIsInQiOiIyIiwicyI6InR1bm5lbC1zZWNyZXQifQ==\nCORE_IMAGE=blancectl-test/server\nNGINX_PIN={nginx}\n\
             CLOUDFLARED_PIN={cloudflared}\nRELEASE_PUBLIC_KEY={}\nBACKUP_AGE_RECIPIENT={backup_key}\n\
             VERIFY_API_KEY=k\nVERIFY_MODEL=small\n",
            self.signer.pk.to_base64()
        );
        std::fs::write(self.dir.path().join(".env"), text).unwrap();
    }

    /// Puts the signed file where a release that is known here has it, so no registry is needed.
    fn sign(&self, sequence: u64, name: &str) {
        let digest = &self.digests[name];
        let release = Release { digest: digest.clone(), sequence, version: "0.1.0".to_owned(), ..Release::default() };
        let folder = self.ctl().layout.release(digest);
        std::fs::create_dir_all(&folder).unwrap();
        let file = serde_json::to_vec(&release).unwrap();
        std::fs::write(folder.join(SIGNATURE), signature(&self.signer, &file)).unwrap();
        std::fs::write(folder.join(FILE), file).unwrap();
    }

    fn ctl(&self) -> Ctl {
        let mut layout = Layout::at(self.dir.path());
        layout.project = PROJECT.to_owned();
        layout.net.clone_from(&self.net);
        layout.ops_port = OPS_PORT;
        layout.room = 1;
        layout.own_program = self.dir.path().join("sbin-blancectl");
        layout.units = self.dir.path().join("units");
        Ctl {
            docker: Box::new(Cli { run: System, project: PROJECT.to_owned() }),
            files: Box::new(Disk::default()),
            http: Box::new(Client::new().unwrap()),
            time: Box::new(RealTime),
            run: Box::new(System),
            say: Box::new(self.say.clone()),
            docker_config: self.dir.path().join("none"),
            layout,
        }
    }

    fn deploy(&self, ctl: &Ctl, name: &str) -> blance_ctl::trouble::Result<()> {
        // A deploy that ends removes the files of releases that never were live, so they come just before.
        self.sequence.set(self.sequence.get() + 1);
        let release = Release::asked(&self.digests[name]).unwrap();
        let order = Order { kind: Kind::Deploy, release, infra: false, accept_faults: false, watch_seconds: 8 };
        self.sign(self.sequence.get(), name);
        deploy(ctl, order)
    }

    fn live(&self) -> (String, String) {
        let state = self.ctl().state().unwrap();
        let slot = state.live.unwrap().name().to_owned();
        (slot, state.live_release().unwrap().digest.clone())
    }

    /// Customers at the address of cloudflared, for so many seconds.
    /// Customers who ask until [`Child::wait_with_output`] closes their input, or for three minutes.
    fn customers(&self) -> Child {
        let image = format!("blancectl-test/server@{}", self.digests["good1"]);
        let network = format!("container:{PROJECT}-cloudflared-1");
        let site = format!("http://{}.1.20", self.net);
        Command::new("docker")
            .args(["run", "-i", "--rm", "--network", &network, &image, "load", &site, "180", "20", "15"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    }
}

fn signature(signer: &minisign::KeyPair, file: &[u8]) -> String {
    minisign::sign(Some(&signer.pk), &signer.sk, std::io::Cursor::new(file), None, None).unwrap().into_string()
}

/// `label@sha256:…` of an image, which is pulled when it is not here.
fn pin(image: &str, label: &str) -> String {
    if !Command::new("docker").args(["image", "inspect", image]).output().unwrap().status.success() {
        sh("docker", &["pull", "-q", image]);
    }
    let digest = sh("docker", &["image", "inspect", "--format", "{{index .RepoDigests 0}}", image]);
    format!("{label}@{}", digest.split_once('@').unwrap().1)
}

/// Four images of the stand-in with the real kit, moved to test addresses.
fn build(kit: &Path, net: &str) -> BTreeMap<&'static str, String> {
    let work = tempfile::tempdir().unwrap();
    let at = |name: &str| work.path().join(name);
    let mut program = std::env::current_exe().unwrap();
    program.pop();
    program.pop();
    std::fs::copy(program.join("examples/stand_in"), at("blance-server")).unwrap();
    std::fs::write(at("blancectl"), "the tool of this release").unwrap();
    // The libraries of this machine: an image without a system needs nothing else.
    for line in sh("ldd", &[at("blance-server").to_str().unwrap()]).lines() {
        if let Some(path) = line.split_whitespace().find(|word| word.starts_with('/')) {
            let target = work.path().join("root").join(path.trim_start_matches('/'));
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::copy(path, target).unwrap();
        }
    }
    sh("cp", &["-R", kit.to_str().unwrap(), at("kit").to_str().unwrap()]);
    move_kit(&at("kit"), net);
    let mut digests = BTreeMap::new();
    for (name, mood) in [("good1", ""), ("good2", ""), ("exit", "exit"), ("errors", "errors")] {
        let dockerfile = format!(
            "FROM scratch\nCOPY root /\nCOPY blance-server blancectl /\nCOPY kit /kit\nENV STAND_IN={mood}\nLABEL name={name}\n\
             USER 10001:10001\nENTRYPOINT [\"/blance-server\"]\n"
        );
        std::fs::write(at("Dockerfile"), dockerfile).unwrap();
        let tag = format!("blancectl-test/server:{name}");
        sh("docker", &["build", "-q", "--provenance=false", "-t", &tag, work.path().to_str().unwrap()]);
        digests.insert(name, sh("docker", &["image", "inspect", "--format", "{{.Id}}", &tag]));
    }
    digests
}

/// Other addresses, another port, and a stand-in for cloudflared, which cannot reach its service here.
fn move_kit(kit: &Path, net: &str) {
    let compose = kit.join("compose/compose.yml");
    let text = std::fs::read_to_string(&compose).unwrap();
    let start = text.find("\n  cloudflared:\n").expect("the service cloudflared") + 1;
    let end = start + text[start..].find("    networks:").expect("its networks");
    let other = "  cloudflared:\n    <<: *hard\n    image: nginx:${NGINX_PIN:?}\n    entrypoint: [sleep, \"3600\"]\n    stop_signal: SIGKILL\n";
    std::fs::write(&compose, format!("{}{other}{}", &text[..start], &text[end..])).unwrap();
    for file in sh("grep", &["-rlE", r"172\.30\.|8082", kit.join("compose").to_str().unwrap()]).lines() {
        let text = std::fs::read_to_string(file).unwrap().replace("172.30.", &format!("{net}."));
        let text = if file.ends_with("compose.yml") {
            text.replace("127.0.0.1:8082:8082", &format!("127.0.0.1:{OPS_PORT}:8082"))
        } else {
            text
        };
        std::fs::write(file, text).unwrap();
    }
}

#[test]
fn a_whole_life_with_real_docker() {
    let Some(kit) = or_skip(kit()) else { return };
    let begin = Instant::now();
    let passed = |what: &str| eprintln!("{:>4} s  {what}", begin.elapsed().as_secs());
    let machine = Machine::new(&kit);
    passed("images");
    let ctl = machine.ctl();
    let shown = |result: blance_ctl::trouble::Result<()>| {
        result.unwrap_or_else(|error| panic!("{error}\n{}", machine.say.text()));
    };

    shown(machine.deploy(&ctl, "good1"));
    assert_eq!(machine.live(), ("blue".to_owned(), machine.digests["good1"].clone()));

    passed("first deploy");

    // Two deploys while customers ask all the time: one good, one that does not start.
    let customers = machine.customers();
    std::thread::sleep(Duration::from_secs(2));
    shown(machine.deploy(&ctl, "good2"));
    machine.deploy(&ctl, "exit").unwrap_err();
    assert!(machine.say.text().contains("this version does not start"), "{}", machine.say.text());
    assert_eq!(machine.live(), ("green".to_owned(), machine.digests["good2"].clone()));
    let output = customers.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    let complaints = String::from_utf8_lossy(&output.stderr);
    let count: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    eprintln!("customers: {text}");
    assert!(count["good"].as_u64().unwrap_or(0) > 5000, "{text} {complaints}");
    let perfect = (count["bad"].as_u64(), count["cut"].as_u64()) == (Some(0), Some(0));
    assert!(perfect, "{text}\n{complaints}\n{}", machine.say.text());
    assert!(count["whole"].as_u64() >= Some(15), "every stream was open during a switch: {text}");

    passed("a good and a bad deploy under load");

    // A version that answers with errors goes back by itself, seen in nginx's own access log.
    let customers = machine.customers();
    std::thread::sleep(Duration::from_secs(2));
    machine.deploy(&ctl, "errors").unwrap_err();
    assert!(machine.say.text().contains("requests ended in an error of the new server"), "{}", machine.say.text());
    assert_eq!(machine.live().1, machine.digests["good2"]);
    customers.wait_with_output().unwrap();

    passed("a version with errors");

    // The way back, by one command.
    shown(rollback(&ctl, None, 6));
    assert_eq!(machine.live().1, machine.digests["good1"]);

    passed("rollback");

    // Another nginx needs permission, and then it comes with the release.
    machine.settings(OTHER_NGINX);
    let again = |infra| Order {
        kind: Kind::Same,
        infra,
        accept_faults: false,
        watch_seconds: 5,
        release: ctl.state().unwrap().live_release().unwrap().clone(),
    };
    deploy(&ctl, again(false)).unwrap_err();
    assert!(machine.say.text().contains("the same command with --infra"), "{}", machine.say.text());
    shown(deploy(&ctl, again(true)));
    let image = sh("docker", &["inspect", "--format", "{{.Config.Image}}", &format!("{PROJECT}-edge-proxy-1")]);
    assert_eq!(image, format!("nginx:{}", pin(&format!("nginx:{OTHER_NGINX}"), OTHER_NGINX)));
    passed("another nginx");
    copies(&machine, &ctl);
    passed("backup and restore");
    doors(&machine, &ctl);
    passed("verify");
    shown(machine::down(&ctl));
    passed("down");
    shown(machine::up(&ctl));
    passed("up");
}

fn copies(machine: &Machine, ctl: &Ctl) {
    let database = machine.dir.path().join("data/blance.db");
    std::fs::write(&database, "database: monday").unwrap();
    backup::now(ctl).unwrap_or_else(|error| panic!("{error}\n{}", machine.say.text()));
    std::fs::write(&database, "database: tuesday").unwrap();
    let paper = machine.dir.path().join("paper");
    std::fs::write(&paper, machine.private.expose()).unwrap();
    let file = backup::newest(ctl).unwrap().unwrap().path.display().to_string();
    let wish = restore::Wish {
        file,
        at: None,
        operator: "budi".to_owned(),
        key_file: Some(paper),
        yes: true,
        accept_faults: false,
    };
    restore::restore(ctl, &wish).unwrap_or_else(|error| panic!("{error}\n{}", machine.say.text()));
    assert_eq!(std::fs::read_to_string(&database).unwrap(), "database: monday, cleaned for budi");
}

fn doors(machine: &Machine, ctl: &Ctl) {
    let before = machine.say.text().lines().count();
    verify::run(ctl, Scope::Local).unwrap();
    let text: Vec<String> = machine.say.text().lines().skip(before).map(str::to_owned).collect();
    for id in ["01", "02", "07", "11", "12", "15", "16", "17", "19"] {
        let line = text.iter().find(|l| l.get(6..8) == Some(id)).unwrap();
        assert!(line.starts_with("PASS"), "{line}\n{}", text.join("\n"));
    }
    machine::maintenance(ctl, true).unwrap();
    let edge = format!("{PROJECT}-edge-proxy-1");
    let ask = |url: &str| sh("docker", &["exec", &edge, "curl", "-s", "-o", "/dev/null", "-w", "%{http_code}", url]);
    assert_eq!(
        (ask("http://127.0.0.1/v1/models"), ask("http://127.0.0.1:8080/")),
        ("503".to_owned(), "503".to_owned())
    );
    machine::maintenance(ctl, false).unwrap();
    assert_eq!(ask("http://127.0.0.1:8080/"), "200");
}

/// The build pushes the signed file as a small image; a real registry gives it back.
#[test]
fn a_signed_file_is_found_in_a_real_registry() {
    let Some(_) = or_skip(kit()) else { return };
    let name = "blancectl-test-registry";
    let _ = Command::new("docker").args(["rm", "-f", name]).output();
    if !Command::new("docker")
        .args(["run", "-d", "--name", name, "-p", "127.0.0.1:0:5000", "registry:3"])
        .output()
        .unwrap()
        .status
        .success()
    {
        return or_skip(Err("the image registry:3 cannot be loaded".to_owned())).unwrap_or_default();
    }
    let port = sh("docker", &["port", name, "5000/tcp"]).rsplit(':').next().unwrap().to_owned();
    let image = format!("127.0.0.1:{port}/someone/blance");
    let signer = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
    let work = tempfile::tempdir().unwrap();
    let digest = |n: u64| format!("sha256:{n:064x}");
    for sequence in [101_u64, 1201, 301] {
        let release = Release { digest: digest(sequence), sequence, ..Release::default() };
        let file = serde_json::to_vec(&release).unwrap();
        std::fs::write(work.path().join(SIGNATURE), signature(&signer, &file)).unwrap();
        std::fs::write(work.path().join(FILE), &file).unwrap();
        std::fs::write(work.path().join("Dockerfile"), format!("FROM scratch\nCOPY {FILE} {SIGNATURE} /\n")).unwrap();
        let tag = format!("{image}:release-{sequence}");
        sh("docker", &["build", "-q", "--provenance=false", "-t", &tag, work.path().to_str().unwrap()]);
        sh("docker", &["push", "-q", &tag]);
        sh("docker", &["image", "rm", "-f", &tag]);
    }
    let http = Client::new().unwrap();
    let registry = Registry::new(&http, &image, None, &signer.pk.to_base64()).unwrap();
    let found = registry.find(&digest(301)).map(|signed| signed.release.sequence);
    let newest = registry.newest(301).map(|signed| signed.map(|s| s.release.sequence));
    let _ = Command::new("docker").args(["rm", "-f", name]).output();
    assert_eq!(found, Ok(301));
    assert_eq!(newest, Ok(Some(1201)));
}
