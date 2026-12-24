//! What goes wrong at night: a full disk, a log that nobody reads, jobs that are moved twice, settings written in a hurry.
#![allow(clippy::unwrap_used, clippy::panic, clippy::print_stderr, reason = "a test ends with the reason")]
#![cfg(not(feature = "testing"))]

use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use blance_testkit::{Port, free_port};
use serde_json::Value;
use tempfile::TempDir;

const PROGRAM: &str = env!("CARGO_BIN_EXE_blance-server");
const MASTER: &str = "1:AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=";

struct Place {
    folder: TempDir,
    blue: [Port; 3],
    green: [Port; 3],
    servers: Vec<Child>,
}

impl Drop for Place {
    fn drop(&mut self) {
        for server in &mut self.servers {
            let _ = server.kill();
            let _ = server.wait();
        }
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

impl Place {
    fn new() -> Self {
        let three = || [free_port(), free_port(), free_port()];
        let place = Self { folder: tempfile::tempdir().unwrap(), blue: three(), green: three(), servers: Vec::new() };
        place.settings(&place.good());
        place
    }

    fn good(&self) -> String {
        let port = self.blue[0].number();
        format!(
            "CORE_MASTER_KEYS={MASTER}\nSITE_URL=http://localhost:{port}\nAPI_URL=http://127.0.0.1:{port}\n\
             OPS_URL=https://box.tail.ts.net:8443\n"
        )
    }

    fn settings(&self, text: &str) {
        std::fs::write(self.path("core.env"), text).unwrap();
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    /// `before` is a line of shell that runs first, for example a limit.
    fn command(&self, slot: &str, data: &Path, before: &str) -> Command {
        let mut command = Command::new("sh");
        command
            .args(["-c", &format!("{before} exec \"$0\" \"$@\""), PROGRAM])
            .env("BLANCE_SETTINGS", self.path("core.env"))
            .env("BLANCE_DATA", data)
            .env("BLANCE_JOURNAL", self.path("journal"))
            .env("BLANCE_SLOT", slot)
            .env("BLANCE_TRUSTED_PROXY", "127.0.0.20")
            .env("BLANCE_OPS_PROXY", "127.0.0.60");
        let ports = if slot == "blue" { &self.blue } else { &self.green };
        for (name, port) in ["BLANCE_PUBLIC_BIND", "BLANCE_OPS_BIND", "BLANCE_INTERNAL_BIND"].iter().zip(ports) {
            command.env(name, port.addr().to_string());
        }
        command
    }

    fn start(&mut self, slot: &str, before: &str) {
        let log = std::fs::File::create(self.path(slot)).unwrap();
        let mut command = self.command(slot, &self.path("data"), before);
        self.servers.push(command.arg("serve").stdout(log.try_clone().unwrap()).stderr(log).spawn().unwrap());
        self.wait_for(slot);
    }

    fn wait_for(&self, slot: &str) {
        let end = Instant::now() + Duration::from_secs(60);
        while !self.say(slot, &["health"]).status.success() {
            assert!(Instant::now() < end, "{}", self.log(slot));
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// A connection from the proxy: the door listens to nobody else.
    fn knock(&self) -> TcpStream {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let socket = runtime.block_on(async {
            let socket = tokio::net::TcpSocket::new_v4().unwrap();
            socket.bind(SocketAddr::new("127.0.0.20".parse().unwrap(), 0)).unwrap();
            socket.connect(self.blue[0].addr()).await.unwrap().into_std().unwrap()
        });
        socket.set_nonblocking(false).unwrap();
        socket
    }

    fn log(&self, slot: &str) -> String {
        std::fs::read_to_string(self.path(slot)).unwrap_or_default()
    }

    fn say(&self, slot: &str, words: &[&str]) -> Output {
        self.command(slot, &self.path("data"), "").args(words).output().unwrap()
    }

    fn json(&self, slot: &str, words: &[&str]) -> Value {
        let said = self.say(slot, words);
        serde_json::from_slice(&said.stdout).unwrap_or_else(|_| panic!("{}{}", text(&said.stdout), text(&said.stderr)))
    }
}

#[test]
fn rule_80_2_take_active_says_good_only_when_this_server_really_has_the_jobs() {
    let mut place = Place::new();
    place.start("blue", "");
    place.start("green", "");
    let mut wrong = Vec::new();
    for turn in 0..8 {
        let slot = ["green", "blue"][turn % 2];
        let said = place.say(slot, &["take-active"]);
        let holder = place.json(slot, &["probe", "facts"])["active_slot"].clone();
        if said.status.success() && holder != slot {
            wrong.push(format!("turn {turn}: take-active in {slot} ended with 0, and the jobs are in {holder}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn infra_13_4_a_server_that_cannot_store_anything_is_not_ready_and_does_not_flood_its_log() {
    let mut place = Place::new();
    // No file of the server may grow beyond 2 MB: for the server that is the same as a full disk.
    place.start("blue", "trap '' XFSZ; ulimit -f 4096;");
    // Commands have no such limit. They fill the log of the database up to the end of what the server may write.
    let large = format!("{{\"x\":\"{}\"}}", "y".repeat(9_000));
    let end = Instant::now() + Duration::from_secs(60);
    let wal = || std::fs::metadata(place.path("data/blance.db-wal")).map_or(0, |file| file.len());
    while wal() < 2 * 1024 * 1024 + 20_000 {
        assert!(Instant::now() < end, "the log has only {} bytes", wal());
        for name in ["backup", "drill", "disk", "replica"] {
            place.say("blue", &["record", name, "--data", &large]);
        }
    }
    while !place.log("blue").contains("a commit failed") {
        assert!(Instant::now() < end, "the server can still write:\n{}", place.log("blue"));
        std::thread::sleep(Duration::from_millis(50));
    }
    let lines = || place.log("blue").matches("a commit failed").count();
    let before = lines();
    std::thread::sleep(Duration::from_secs(5));
    let more = lines() - before;
    let ready = place.json("blue", &["probe", "get", "ops", "/readyz"]);
    assert!(
        ready["status"] == 503 && more < 50,
        "every commit fails, and /readyz says {} {}; {more} equal lines in the log within 5 seconds",
        ready["status"],
        ready["body"]
    );
}

#[test]
fn security_10_a_line_that_met_a_full_disk_never_spoils_the_next_one() {
    let mut place = Place::new();
    place.start("blue", "");
    assert!(place.say("blue", &["operator", "invite", "dian"]).status.success());
    let _ = Command::new("kill").arg(place.servers[0].id().to_string()).status();
    place.servers[0].wait().unwrap();
    // The journal ends a few bytes before the place where the disk is full: 16 MB, far more than the database needs.
    let journal = place.path("journal/closed.jsonl");
    let line = "{\"at\":\"2026-12-23T07:00:00.000Z\",\"kind\":\"key_deleted\",\"id\":\"key_0000000000000000\"}\n";
    let most = 16 * 1024 * 1024 - 30;
    let mut lines = line.repeat(most / line.len() - 1);
    let rest = most - lines.len();
    lines.push_str(&format!("{}{}\n", &line[..line.len() - 1], " ".repeat(rest - line.len())));
    std::fs::write(&journal, &lines).unwrap();
    place.servers.clear();
    place.start("blue", "");
    let mut full = place.command("blue", &place.path("data"), "trap '' XFSZ; ulimit -f 32768;");
    let said = full.args(["switch", "set", "country", "sg", "--reason", "checking"]).output().unwrap();
    assert!(said.status.success(), "{}", text(&said.stderr));
    // The command could write only the beginning of its line. The running server hands the line over, and its row goes.
    let end = Instant::now() + Duration::from_secs(20);
    let written = || std::fs::read_to_string(&journal).unwrap()[lines.len()..].to_owned();
    while !written().contains("country|SG\"}\n") {
        assert!(Instant::now() < end, "{}", written());
        std::thread::sleep(Duration::from_millis(50));
    }
    let readable = |line: &&str| serde_json::from_str::<Value>(line).is_ok();
    assert!(
        written().lines().filter(readable).any(|line| line.contains("country|SG")),
        "a restore cannot read what was closed: {}",
        written()
    );
}

#[test]
fn rule_80_1_one_line_written_wrong_does_not_hide_the_other_mistakes() {
    let place = Place::new();
    place.settings("SITE_URL=nonsense\nMAIL_MODE=pigeon\nONE LINE WITHOUT A SIGN\n");
    let said = text(&place.say("blue", &["check-config"]).stderr);
    for name in ["line 3", "CORE_MASTER_KEYS", "SITE_URL", "MAIL_MODE"] {
        assert!(said.contains(name), "{name} is not named in: {said}");
    }
}

#[test]
fn a_variable_of_somebody_else_does_not_end_a_command() {
    let place = Place::new();
    let mut command = place.command("blue", &place.path("data"), "");
    command.env("LESS_TERMCAP", std::ffi::OsStr::from_bytes(b"\xff\xfe"));
    let said = command.arg("check-config").output().unwrap();
    assert_eq!(said.status.code(), Some(0), "{}", text(&said.stderr));
}

#[test]
fn rule_80_7_a_server_whose_log_nobody_reads_any_more_still_stops_in_order() {
    let mut place = Place::new();
    let mut command = place.command("blue", &place.path("data"), "");
    let mut server = command.arg("serve").stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let (out, err) = (server.stdout.take(), server.stderr.take());
    place.servers.push(server);
    place.wait_for("blue");
    drop((out, err));
    let _ = Command::new("kill").arg(place.servers[0].id().to_string()).status();
    let status = place.servers[0].wait().unwrap();
    assert_eq!(status.code(), Some(0), "{status}");
}

/// Whoever collects the log hangs: the pipe is full after 64 KB, and nothing of ours may wait for it.
#[test]
fn standards_15_1_a_server_whose_log_is_not_read_goes_on_answering() {
    let mut place = Place::new();
    let mut command = place.command("blue", &place.path("data"), "");
    command.arg("serve").stdout(Stdio::piped()).stderr(Stdio::null());
    place.servers.push(command.spawn().unwrap());
    place.wait_for("blue");
    // Every request with a wrong key is a line.
    let host = format!("127.0.0.1:{}", place.blue[0].number());
    for _ in 0..500 {
        let mut socket = place.knock();
        socket.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let ask = format!(
            "POST /v1/messages HTTP/1.1\r\nHost: {host}\r\nX-Blance-Door: api\r\nX-Real-IP: 203.0.113.9\r\n\
             x-api-key: sk-wrong\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
        );
        socket.write_all(ask.as_bytes()).unwrap();
        let mut answer = Vec::new();
        socket.read_to_end(&mut answer).unwrap();
        assert!(answer.starts_with(b"HTTP/1.1 4"), "{}", text(&answer));
    }
    let _ = Command::new("kill").arg(place.servers[0].id().to_string()).status();
    assert_eq!(place.servers[0].wait().unwrap().code(), Some(0));
    // It had written as much as the pipe takes, so it did meet the end.
    let mut read = vec![0; 60_000];
    place.servers[0].stdout.take().unwrap().read_exact(&mut read).unwrap();
}

#[test]
fn standards_15_1_half_a_form_does_not_keep_a_connection_for_ever() {
    let mut place = Place::new();
    place.start("blue", "");
    let host = format!("localhost:{}", place.blue[0].number());
    let half = |path: &str| {
        let mut socket = place.knock();
        let head = format!(
            "POST {path} HTTP/1.1\r\nHost: {host}\r\nX-Blance-Door: web\r\nX-Real-IP: 203.0.113.9\r\n\
             Origin: http://{host}\r\nSec-Fetch-Site: same-origin\r\n\
             Content-Type: application/x-www-form-urlencoded\r\nContent-Length: 200\r\n\r\na=b"
        );
        socket.write_all(head.as_bytes()).unwrap();
        socket
    };
    let (mut token, mut login) = (half("/oauth/token"), half("/login"));
    let status = |socket: &mut TcpStream, seconds: u64| {
        socket.set_read_timeout(Some(Duration::from_secs(seconds))).unwrap();
        let mut start = [0; 12];
        socket.read_exact(&mut start).map(|()| text(&start)).unwrap_or_else(|error| format!("nothing: {error}"))
    };
    assert_eq!(status(&mut token, 45), "HTTP/1.1 408", "the account API has a limit of 30 seconds");
    let answer = status(&mut login, 10);
    assert!(answer.starts_with("HTTP/1.1"), "a form of a page, 10 seconds later: {answer}");
}
