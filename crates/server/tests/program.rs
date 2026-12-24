//! The program as customers get it, without the feature for tests: what each command says, what the doors answer, and what an
//! operator at the machine can do. What needs a model maker or a clock that moves is tested in `crates/e2e`.
#![allow(clippy::unwrap_used, clippy::panic, reason = "a test ends with the reason")]
#![cfg(not(feature = "testing"))]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use blance_testkit::{Port, free_port};
use serde_json::Value;
use tempfile::TempDir;

const PROGRAM: &str = env!("CARGO_BIN_EXE_blance-server");
const MASTER: &str = "1:AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=";
const OTHER: &str = "2:AgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgI=";

/// A folder like `/opt/blance` with a settings file, and three ports.
struct Place {
    folder: TempDir,
    ports: [Port; 3],
    server: Option<Child>,
}

impl Drop for Place {
    fn drop(&mut self) {
        if let Some(mut server) = self.server.take() {
            let _ = server.kill();
            let _ = server.wait();
        }
    }
}

struct Said {
    is_good: bool,
    out: String,
    err: String,
}

impl Said {
    #[track_caller]
    fn good(self) -> String {
        assert!(self.is_good, "{}{}", self.out, self.err);
        self.out
    }

    #[track_caller]
    fn bad(self) -> String {
        assert!(!self.is_good, "it should have failed: {}", self.out);
        self.err
    }
}

impl Place {
    fn new() -> Self {
        let place =
            Self { folder: tempfile::tempdir().unwrap(), ports: [free_port(), free_port(), free_port()], server: None };
        place.settings(MASTER, "");
        place
    }

    fn settings(&self, masters: &str, more: &str) {
        let port = self.ports[0].number();
        let text = format!(
            "CORE_MASTER_KEYS={masters}\nSITE_URL=http://localhost:{port}\nAPI_URL=http://127.0.0.1:{port}\n\
             OPS_URL=https://box.tail.ts.net:8443\n{more}"
        );
        std::fs::write(self.path("core.env"), text).unwrap();
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn command(&self, data: &Path) -> Command {
        let mut command = Command::new(PROGRAM);
        command
            .env("BLANCE_SETTINGS", self.path("core.env"))
            .env("BLANCE_DATA", data)
            .env("BLANCE_JOURNAL", self.path("journal"))
            .env("BLANCE_SLOT", "blue")
            .env("BLANCE_TRUSTED_PROXY", "127.0.0.20")
            .env("BLANCE_OPS_PROXY", "127.0.0.60");
        for (name, port) in ["BLANCE_PUBLIC_BIND", "BLANCE_OPS_BIND", "BLANCE_INTERNAL_BIND"].iter().zip(&self.ports) {
            command.env(name, port.addr().to_string());
        }
        command
    }

    fn start(&mut self) {
        let log = std::fs::File::create(self.path("log")).unwrap();
        let mut command = self.command(&self.path("data"));
        self.server = Some(command.arg("serve").stdout(log.try_clone().unwrap()).stderr(log).spawn().unwrap());
        let end = Instant::now() + Duration::from_secs(60);
        while !self.say("health").is_good {
            assert!(Instant::now() < end, "{}", std::fs::read_to_string(self.path("log")).unwrap());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn stop(&mut self) {
        let mut server = self.server.take().unwrap();
        assert!(Command::new("kill").arg(server.id().to_string()).status().unwrap().success());
        assert_eq!(server.wait().unwrap().code(), Some(0));
    }

    /// Runs a command; its words are separated by one space.
    fn say(&self, line: &str) -> Said {
        self.say_with(line, "", &self.path("data"))
    }

    fn say_with(&self, line: &str, input: &str, data: &Path) -> Said {
        use std::io::Write as _;
        let mut command = self.command(data);
        command.args(line.split(' ')).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command.spawn().unwrap();
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        let output = child.wait_with_output().unwrap();
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        Said { is_good: output.status.success(), out: text(&output.stdout), err: text(&output.stderr) }
    }
}

/// Only what this crate adds. In a run over several crates cargo gives this program the features that the tests of the others
/// need, so what they add is looked for in the finished program by `cargo xtask sealed`.
#[test]
fn rule_80_5_the_program_for_customers_knows_no_switch_for_tests() {
    let program = std::fs::read(PROGRAM).unwrap();
    for text in ["TEST_CLOCK_FILE", "ready-file"] {
        assert!(!program.windows(text.len()).any(|part| part == text.as_bytes()), "{text}");
    }
}

#[test]
fn what_is_wrong_is_said_in_plain_words_before_anything_starts() {
    let place = Place::new();
    assert!(place.say("health").bad().contains("Nothing answers at"));
    assert!(place.say("keys status").bad().contains("There is no database at"));
    assert!(place.say("probe get web /login").bad().contains("Nothing answers"));
    std::fs::write(place.path("core.env"), "CORE_MASTER_KEYS=1:short\nSITE_URL=x\nLINE").unwrap();
    assert!(place.say("check-config").bad().contains("write NAME=value"));
    std::fs::write(place.path("core.env"), "CORE_MASTER_KEYS=1:short\nSITE_URL=x").unwrap();
    let said = place.say("serve").bad();
    for name in ["CORE_MASTER_KEYS", "SITE_URL", "API_URL", "OPS_URL"] {
        assert!(said.contains(&format!("  {name}: ")), "{name} in {said}");
    }
    assert!(!said.contains("short"), "a value may be a secret: {said}");
    assert!(!place.path("data").exists());
    let doctor: Value = serde_json::from_str(&place.say("doctor --json").out).unwrap();
    assert_eq!(doctor["ok"], false);
}

/// `Operator::at_the_machine` has the rights of an owner. A door that used it would give them to every visitor.
#[test]
fn only_commands_and_jobs_sit_at_the_machine() {
    fn walk(folder: &Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, found);
            } else if std::fs::read_to_string(&path).is_ok_and(|text| text.contains("at_the_machine(")) {
                found.push(path.to_string_lossy().split_once("/crates/").unwrap().1.to_owned());
            }
        }
    }
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut found = Vec::new();
    for entry in std::fs::read_dir(crates).unwrap() {
        let sources = entry.unwrap().path().join("src");
        if sources.is_dir() {
            walk(&sources, &mut found);
        }
    }
    found.retain(|file| !file.starts_with("server/src/commands/") && !file.starts_with("server/src/jobs/"));
    assert_eq!(found, ["accounts/src/who.rs"], "only the place that makes it");
}

#[test]
fn an_operator_at_the_machine_can_do_everything_that_the_runbook_names() {
    let mut place = Place::new();
    place.start();
    let good = |line: &str| place.say(line).good();

    assert!(good("operator invite sari --role staff").contains("https://box.tail.ts.net:8443/invite?t="));
    assert!(good("operator invite dian").contains("/invite?t="));
    assert!(place.say("operator invite A!").bad().len() > 10);
    good("operator off sari");
    let list = good("operator list");
    assert!(list.contains("dian  owner  invited") && list.contains("sari  staff  off"), "{list}");
    assert!(
        place.say("operator reset-2fa nobody").bad().contains("nobody")
            || place.say("operator off nobody").bad().len() > 5
    );

    let status = good("keys status");
    assert!(status.contains("Paper copy: never compared") && status.contains("lookup"), "{status}");
    let data = place.path("data");
    assert!(place.say_with("keys confirm-copy", "00000000\n", &data).bad().contains("not the fingerprint"));
    // The whole key from the paper is as good as its fingerprint.
    place.say_with("keys confirm-copy", &format!("{MASTER}\n"), &data).good();
    assert!(good("keys status").contains("Paper copy: compared on "));
    good("keys rotate customer");
    assert!(place.say("keys rotate identity").bad().len() > 10);
    assert!(place.say("keys rotate moon").bad().contains("There is no purpose"));
    assert!(good("keys rewrap").starts_with("0 data keys"));

    good("switch set all --reason checking --public Back_soon --stop-running --minutes 30");
    assert!(good("switch list").contains("checking"));
    assert!(good("switch lift all --reason checked").contains("Lifted"));
    assert!(good("switch lift all --reason checked").contains("It was not set"));
    good("switch set country sg --reason checking");
    good("switch set signup --reason checking");
    for (what, says) in [
        ("customer nobody", "There is no customer"),
        ("model nothing", "There is no model"),
        ("provider nothing", "There is no provider"),
        ("key key_x", "There is no key"),
        ("country indonesia", "There is no country"),
        ("moon", "There is no \"moon\""),
        ("key", "Write which key"),
    ] {
        let said = place.say(&format!("switch set {what} --reason checking")).bad();
        assert!(said.contains(says), "{what}: {said}");
    }

    assert!(good("audit verify").contains("The log is whole. Its end: "));
    let end = good("audit verify").rsplit(' ').next().unwrap().trim().to_owned();
    good("switch lift signup --reason checked");
    good(&format!("audit verify --head {end}"));
    assert!(good("orders list").contains("There is no payment"));
    assert!(place.say("orders list --state moon").bad().contains("There is no state"));
    assert!(good("payments reconcile --since 2026-12-01").contains("0 asked"));
    assert!(place.say("payments reconcile --since tomorrow").bad().contains("--since is a day"));
    assert!(place.say("import --from /nothing.db --rate 16500").bad().contains("There is no database at /nothing.db"));
    assert!(good("migrate").contains("up to date"));
    good("record backup --data {\"file\":\"x\"}");
    good("take-active");
    let journal = std::fs::read_to_string(place.path("journal/closed.jsonl")).unwrap();
    assert!(journal.contains("switch_set") && journal.contains("operator_off"), "{journal}");

    let copy = place.path("copy/blance.db");
    good(&format!("backup-into {}", copy.display()));
    assert!(place.say(&format!("backup-into {}", copy.display())).bad().contains("exists already"));
    place.stop();
    let doctor = place.say_with("doctor", "", copy.parent().unwrap()).good();
    assert!(doctor.contains("are good"), "{doctor}");

    // A changed master key: the new one first, the old one behind it, until everything is wrapped again.
    place.settings(OTHER, "");
    let said = place.say("doctor");
    assert!(!said.is_good && said.out.contains("master"), "{}", said.out);
    assert!(place.say("migrate --dry-run").bad().contains("master"));
    assert!(place.say("serve").bad().contains("master"));
    place.settings(&format!("{OTHER},{MASTER}"), "");
    assert!(place.say("keys rewrap").good().starts_with("6 data keys"));
    place.settings(OTHER, "");
    place.say("doctor").good();
}

#[test]
fn a_database_with_a_changed_row_is_found_by_the_doctor() {
    let mut place = Place::new();
    place.start();
    place.say("operator invite dian").good();
    place.stop();
    let bytes = std::fs::read(place.path("data/blance.db")).unwrap();
    // The word stands in the audit log. Another one of the same length keeps the file whole and breaks the chain.
    let word = b"operator.invited";
    let at = bytes.windows(word.len()).position(|part| part == word).expect("the audit log names what was done");
    let mut changed = bytes;
    changed[at..at + word.len()].copy_from_slice(b"operator.invixed");
    std::fs::write(place.path("data/blance.db"), changed).unwrap();
    let said = place.say("doctor");
    assert!(!said.is_good && said.out.contains("The audit log is wrong"), "{}", said.out);
    assert!(place.say("audit verify").bad().contains("is not what was written"));
}
