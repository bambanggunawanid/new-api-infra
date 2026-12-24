//! What stands in the files around the program: Compose, units, scripts for the host, workflows, Makefile, runbook. The
//! old kit promised each of these things. `deploy/test/edge.sh` proves what nginx does with its files.

#![allow(clippy::unwrap_used, clippy::panic, reason = "a test may stop at the first surprise")]

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(path: &str) -> String {
    std::fs::read_to_string(root().join(path)).unwrap_or_else(|error| panic!("{path}: {error}"))
}

/// Lines without remarks, so that a sentence about a rule never counts as the rule.
fn bare(text: &str) -> String {
    let own = |line: &&str| !matches!(line.trim_start().get(..1), Some("#") | None);
    text.lines().filter(own).collect::<Vec<_>>().join("\n")
}

/// What stands below `name:` at this depth, up to the next name beside it.
fn part(text: &str, depth: usize, name: &str) -> String {
    let start = format!("{}{name}:", " ".repeat(depth));
    let mut lines = text.lines().skip_while(|line| *line != start && !line.starts_with(&format!("{start} ")));
    let first = lines.next().unwrap_or_else(|| panic!("there is no {name}"));
    let inside = lines.take_while(|line| line.is_empty() || line.len() - line.trim_start().len() > depth);
    std::iter::once(first).chain(inside).collect::<Vec<_>>().join("\n")
}

fn names(text: &str, depth: usize) -> Vec<String> {
    let at = |line: &&str| line.len() - line.trim_start().len() == depth && !line.trim_start().starts_with(['-', '<']);
    let name = |line: &str| line.trim().split_once(':').map(|(name, _)| name.to_owned());
    text.lines().filter(at).filter_map(name).collect()
}

struct Compose {
    all: String,
    services: String,
}

impl Compose {
    fn read() -> Self {
        let all = bare(&read("deploy/compose/compose.yml"));
        let services = part(&all, 0, "services");
        Self { all, services }
    }

    /// A service with the blocks it takes over, as Compose merges them.
    fn service(&self, name: &str) -> String {
        let mut text = part(&self.services, 2, name);
        let mut from = 0;
        while let Some(at) = text[from..].find("<<: *") {
            let anchor: String =
                text[from + at + 5..].chars().take_while(|c| c.is_alphanumeric() || *c == '-').collect();
            from += at + 5;
            let head = self.all.lines().find(|line| line.ends_with(&format!("&{anchor}"))).unwrap();
            let block = part(&self.all, 0, head.split(':').next().unwrap());
            text += &format!("\n{block}");
        }
        text
    }
}

/// PAR-302, PAR-303, PAR-338, PAR-340: what runs, and the one door of the machine.
#[test]
fn par_302_seven_services_and_one_port_that_only_this_machine_reaches() {
    let compose = Compose::read();
    let services = names(&compose.services, 2);
    assert_eq!(services, ["core-blue", "core-green", "bot", "edge-proxy", "ops-proxy", "cloudflared", "litestream"]);
    for optional in ["bot", "litestream"] {
        assert!(compose.service(optional).contains("profiles: ["), "{optional} has to be asked for");
    }
    let ports: Vec<&str> = compose.all.lines().filter(|line| line.trim_start().starts_with("ports:")).collect();
    assert_eq!(ports, [r#"    ports: ["127.0.0.1:8082:8082"]"#]);
    assert!(compose.service("ops-proxy").contains("127.0.0.1:8082:8082"));
    for service in &services {
        let text = compose.service(service);
        assert!(!text.contains("network_mode") && !text.contains("expose:"), "{service}");
        let image = text.lines().find(|line| line.trim_start().starts_with("image:")).unwrap();
        assert!(image.contains("@${") || image.contains("_PIN:?"), "{service} has a floating image: {image}");
        assert!(!image.to_lowercase().contains("traefik"), "{image}");
    }
    // Only the tunnel leads in: it reaches the internet and the edge, and nothing else reaches the edge from outside.
    assert_eq!(names(&part(&compose.service("cloudflared"), 4, "networks"), 6), ["tunnel", "tunnel_egress"]);
    assert_eq!(names(&part(&compose.service("edge-proxy"), 4, "networks"), 6), ["tunnel", "app"]);
    for inside in ["tunnel", "app", "opsapp"] {
        assert!(part(&part(&compose.all, 0, "networks"), 2, inside).contains("internal: true"), "{inside}");
    }
    // The pins of the settings file are digests.
    for pin in ["NGINX_PIN", "CLOUDFLARED_PIN", "LITESTREAM_PIN"] {
        let settings = read(".env.example");
        let value = settings.lines().find_map(|line| line.strip_prefix(&format!("{pin}="))).unwrap();
        let digest = value.split_once("@sha256:").unwrap().1;
        assert!(digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()), "{pin}={value}");
    }
}

/// PAR-304, PAR-305: everything comes back after a fall, says how it is, and can do as little as possible.
#[test]
fn par_304_every_container_restarts_is_watched_and_has_no_rights() {
    let compose = Compose::read();
    for service in names(&compose.services, 2) {
        let text = compose.service(&service);
        for rule in [
            "restart: unless-stopped",
            "read_only: true",
            "cap_drop: [ALL]",
            r#"security_opt: ["no-new-privileges:true"]"#,
            r#"options: {max-size: 20m, max-file: "5"}"#,
            "mem_limit:",
            "pids_limit:",
            "stop_grace_period:",
        ] {
            assert!(text.contains(rule), "{service} lacks {rule}");
        }
        // Both have nobody who asks for them: the bot is seen in the console, the replica by blancectl.
        assert!(text.contains("healthcheck:") || ["bot", "litestream"].contains(&service.as_str()), "{service}");
    }
    for core in ["core-blue", "core-green"] {
        let text = compose.service(core);
        assert!(text.contains(r#"user: "10001:10001""#) && text.contains("/data:/data"), "{core}");
        assert!(text.contains("stop_grace_period: 930s"), "{core}: running answers end (PAR-306)");
    }
    let bot = compose.service("bot");
    assert!(bot.contains(r#"user: "10002:10002""#) && !bot.contains("/data"), "the bot never sees the database");
}

/// PAR-323: the first script of a machine. It can run again and again, and it asks before it touches the firewall.
#[test]
fn par_323_the_bootstrap_prepares_everything_a_new_machine_needs() {
    let script = bare(&read("deploy/host/bootstrap.sh"));
    for (what, line) in [
        ("packages", "unattended-upgrades fail2ban iptables"),
        ("the time zone", "/usr/share/zoneinfo/Asia/Jakarta"),
        ("security updates", r#"APT::Periodic::Unattended-Upgrade "1";"#),
        ("fail2ban", "maxretry = 5"),
        ("buffers of the kernel", "net.core.rmem_max = 7500000"),
        ("Docker", "docker-ce docker-ce-cli containerd.io"),
        ("the user of the server", "account blance 10001"),
        ("the folder of the database", r#"install -d -o 10001 -g 10001 -m 0750 "${DIR}"/{data,journal,litestream}"#),
        ("the settings, for root only", r#"install -o root -g root -m 0400 "${TOP}/.env.example" "${ENV_FILE}""#),
        ("a new master key", r#"printf '1:%s\n' "$(openssl rand -base64 32)" | set_setting CORE_MASTER_KEYS"#),
        ("the timers", "units enable --now blance-backup.timer blance-watch.timer blance-drill.timer"),
        ("Tailscale with SSH", "--accept-dns=false --ssh"),
        ("the operators' door", "tailscale serve --bg --https=8443 http://127.0.0.1:8082"),
        ("no funnel", "tailscale funnel reset"),
    ] {
        assert!(script.contains(line), "{what}");
    }
    assert!(!script.contains("--bg --https=443"), "the operators' door has one port");
    // Again: settings that are there stay, a file that is the same is not written.
    assert!(script.contains(r#"if [[ ! -f "${ENV_FILE}" ]]; then"#) && script.contains(r#"cmp -s "$2" "$3""#));
    // Every step can be rehearsed.
    let steps = script.lines().filter(|line| line.ends_with("() {") && !line.starts_with(' ')).count();
    assert!(steps > 15, "{steps}");
    for step in [
        "system_packages",
        "docker_engine",
        "accounts_and_folders",
        "settings_file",
        "firewall",
        "system_units",
        "tailnet",
    ] {
        let inside = script.split(&format!("\n{step}() {{")).nth(1).unwrap().split("\n}").next().unwrap();
        assert!(inside.contains("only_say"), "{step} cannot be rehearsed");
    }
    let run = Command::new("bash").arg("-n").arg(root().join("deploy/host/bootstrap.sh")).status().unwrap();
    assert!(run.success());
}

/// The script that closes port 22, with stand-ins for everything it asks. `None`: this user cannot become root here.
fn close_ssh(
    from: &str,
    tailscale: &str,
    password: &str,
    more: &[&str],
) -> Option<(bool, String, String, tempfile::TempDir)> {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    let rules =
        "*filter\n-A INPUT -p tcp -m state --state NEW -m tcp --dport 22 -j ACCEPT\n-A INPUT -j REJECT\nCOMMIT\n";
    std::fs::write(
        path("rules.v4"),
        if more.is_empty() {
            rules.to_owned()
        } else {
            rules.replacen("-A INPUT -p tcp -m state --state NEW -m tcp --dport 22 -j ACCEPT\n", "", 1)
        },
    )
    .unwrap();
    std::fs::write(path("open"), "").unwrap();
    if !more.is_empty() {
        std::fs::remove_file(path("open")).unwrap();
    }
    let open = path("open").display().to_string();
    let stand_in = |name: &str, body: String| {
        std::fs::write(path(name), format!("#!/bin/bash\n{body}\n")).unwrap();
        std::fs::set_permissions(path(name), std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    stand_in(
        "iptables",
        format!(
            "case \"$*\" in *' -C INPUT'*) [[ -e {open} ]] ;; *' -D INPUT'*) rm {open} ;; *' -I INPUT'*|*' -A INPUT'*) touch {open} ;; \
             *' -L INPUT'*) echo '1 REJECT' ;; *) true ;; esac"
        ),
    );
    stand_in(
        "tailscale",
        format!(
            "case \"$1\" in status) echo '{{\"BackendState\":\"{tailscale}\"}}' ;; debug) echo '{{\"RunSSH\":true}}' ;; esac"
        ),
    );
    stand_in("passwd", format!("echo \"ubuntu {password} 2026-01-01\""));
    // The only change: the file of the machine is one of the test.
    let script = read("deploy/host/close-public-ssh.sh");
    let changed = script.replacen("FILE=/etc/iptables/rules.v4", &format!("FILE={}", path("rules.v4").display()), 1);
    assert_ne!(script, changed);
    std::fs::write(path("script.sh"), changed).unwrap();
    let is_root = String::from_utf8(Command::new("id").arg("-u").output().unwrap().stdout).unwrap().trim() == "0";
    let mut command = Command::new(if is_root { "env" } else { "sudo" });
    if !is_root {
        command.args(["-n", "env"]);
    }
    let search = format!("PATH={}:{}", dir.path().display(), std::env::var("PATH").unwrap());
    let output = command
        .args([search.as_str(), "OPS_USER=ubuntu", &format!("SSH_CONNECTION={from} 50000 10.0.0.1 22"), "bash"])
        .arg(path("script.sh"))
        .args(more)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stderr).into_owned() + &String::from_utf8_lossy(&output.stdout);
    if said.contains("a password is required") {
        assert!(std::env::var("CI").is_err(), "this test must run in CI");
        eprintln!("SKIPPED: nobody can become root here");
        return None;
    }
    let is_open = path("open").exists();
    assert_eq!(std::fs::read_to_string(path("rules.v4")).unwrap().contains("--dport 22"), is_open, "{said}");
    Some((is_open, said, output.status.code().unwrap().to_string(), dir))
}

/// PAR-331: whoever would lock themselves out is stopped before anything changes, and there is a way back.
#[test]
fn par_331_ssh_is_closed_only_from_the_tailnet_and_can_be_opened_again() {
    for (from, tailscale, password, is_open, says) in [
        ("203.0.113.7", "Running", "P", true, "not from your tailnet"),
        ("100.64.0.9", "Stopped", "P", true, "Tailscale is not connected"),
        ("100.64.0.9", "Running", "L", true, "has no password"),
        ("100.64.0.9", "Running", "P", false, "Port 22 is closed."),
    ] {
        let Some((open, said, code, _)) = close_ssh(from, tailscale, password, &[]) else { return };
        assert_eq!((open, code == "0"), (is_open, !is_open), "{from} {tailscale} {password}: {said}");
        assert!(said.contains(says), "{said}");
    }
    let (open, said, ..) = close_ssh("100.64.0.9", "Running", "P", &["--reopen"]).unwrap();
    assert!(open && said.contains("Port 22 is open again"), "{said}");
}

/// PAR-329, PAR-332, PAR-346: the clock of the machine, and who may reach it in the tailnet.
#[test]
fn par_332_the_backup_runs_every_night_and_the_tailnet_reaches_two_ports() {
    let timer = read("deploy/systemd/blance-backup.timer");
    assert!(timer.contains("OnCalendar=*-*-* 02:30:00 Asia/Jakarta\n") && timer.contains("Persistent=true"));
    for (unit, command) in [("backup", "backup"), ("drill", "drill"), ("watch", "watch"), ("deploy@", "deploy %i")] {
        let unit = read(&format!("deploy/systemd/blance-{unit}.service"));
        assert!(unit.contains(&format!("ExecStart=/usr/local/sbin/blancectl {command}\n")), "{command}");
        assert!(unit.contains("NoNewPrivileges=true"), "{command}");
    }
    let settings = read(".env.example");
    for days in ["BACKUP_KEEP_DAYS=14\n", "BACKUP_REMOTE_KEEP_DAYS=30\n"] {
        assert!(settings.contains(days), "{days}");
    }
    let rules: String = read("deploy/host/tailscale-acl.hujson")
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(rules.matches(r#""action": "accept""#).count(), 1);
    assert!(rules.contains(r#""dst": ["blance:22,8443"]"#) && !rules.contains(r#""*""#), "{rules}");
}

/// PAR-333, PAR-334, PAR-337, PAR-345: what a push does, and that nobody else's code comes near the server.
#[test]
fn par_333_a_push_is_checked_built_signed_and_deployed_and_a_pull_request_never_gets_there() {
    let flow = |name: &str| bare(&read(&format!(".github/workflows/{name}.yml")));
    let image = flow("image");
    assert!(part(&image, 0, "on").contains("branches: [main]") && !image.contains("pull_request"));
    assert_eq!(names(&part(&image, 0, "jobs"), 2), ["check", "build", "sign", "deploy"]);
    let job = |name: &str| part(&part(&image, 0, "jobs"), 2, name);
    assert!(job("check").contains("uses: ./.github/workflows/ci.yml"));
    assert!(job("build").contains("runs-on: ubuntu-24.04-arm"), "for the processor of the server, and not on it");
    assert!(job("sign").contains("needs: [check, build]") && job("sign").contains("environment: release"));
    assert!(!job("sign").contains("actions/checkout") && !job("sign").contains("cargo"), "nothing runs beside the key");
    assert!(
        job("deploy").contains("needs: [build, sign]")
            && job("deploy").contains("digest: ${{ needs.build.outputs.digest }}")
    );

    let deploy = flow("deploy");
    assert!(!deploy.contains("pull_request") && !deploy.contains("actions/checkout") && !deploy.contains("secrets."));
    assert!(deploy.contains("group: production") && deploy.contains("cancel-in-progress: false"), "one at a time");
    assert_eq!(deploy.matches("sudo ").count(), 1, "one command");
    let sudoers = bare(&read("deploy/host/sudoers"));
    assert_eq!(sudoers, r"ghrunner ALL=(root) NOPASSWD: /usr/local/sbin/blance-deploy ^sha256\:[0-9a-f]{64}$");

    for entry in std::fs::read_dir(root().join(".github/workflows")).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        let text = flow(name.trim_end_matches(".yml"));
        assert_eq!(text.contains("self-hosted"), name == "deploy.yml", "{name}");
        assert!(!text.contains("pull_request_target"), "{name}");
    }

    let ci = flow("ci");
    assert!(part(&ci, 0, "on").contains("pull_request:"));
    for step in [
        "uses: ./.github/workflows/lint.yml",
        "cargo fmt --all --check",
        "cargo clippy --workspace --all-targets --locked -- -D warnings",
        "cargo deny check",
        "cargo xtask names",
        "cargo xtask parity",
        "cargo xtask young",
        "cargo xtask e2e",
        "cargo llvm-cov nextest --locked --profile ci",
        ".github/coverage.sh coverage.json",
        "cargo nextest run --locked --profile ci -p blance-server",
        "cargo nextest run --locked --profile ci -p blance-ctl --test docker",
        "cargo xtask live --pack live.tar",
        ".github/live.sh live.tar",
        "test: [e40, e41, e42, e43]",
    ] {
        assert!(ci.contains(step), "{step}");
    }
    assert!(!ci.contains("continue-on-error"), "what is red stays red");
    // Tests run in parts, so one crate could be forgotten.
    let tested = |name: &str| {
        ci.contains(&format!("-p blance-{name} "))
            || ci.contains(&format!("-p blance-{name}\n"))
            || ci
                .lines()
                .filter_map(|line| line.split_once("crates: "))
                .any(|(_, list)| list.trim_end_matches('}').split_whitespace().any(|own| own == name))
    };
    for entry in std::fs::read_dir(root().join("crates")).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        // `cargo xtask e2e` runs one of these two, desktop.yml the other.
        assert!(["e2e", "desktop"].contains(&name.as_str()) || tested(&name), "no job of ci.yml tests {name}");
    }
    let lint = flow("lint");
    for step in ["deploy/check.sh", "deploy/test/edge.sh", "deploy/test/installers.sh"] {
        assert!(lint.contains(&format!("run: {step}")), "{step}");
    }
    assert!(read("Cargo.toml").contains(r#"unsafe_code = "forbid""#));
}

/// PAR-335, PAR-336: the names that people type. A name whose work has gone says what does it now.
#[test]
fn par_335_every_old_target_of_make_works_or_says_what_took_its_place() {
    let makefile = read("Makefile");
    let is_target = |name: &str| makefile.lines().any(|line| line.starts_with(&format!("{name}:")));
    for name in [
        "help",
        "init",
        "up",
        "down",
        "restart",
        "logs",
        "status",
        "ps",
        "backup",
        "backup-before-deploy",
        "deploy",
        "verify",
        "verify-local",
        "pin-tag",
        "pins",
        "prepin",
        "upgrade",
        "rollback",
        "rollback-config",
        "restore",
        "ops-url",
        "lint",
    ] {
        assert!(is_target(name), "make {name}");
    }
    for (name, says) in [
        ("backup-before-deploy", "make backup"),
        ("pin-tag", "make pins"),
        ("prepin", "make deploy-infra"),
        ("upgrade", "make deploy DIGEST="),
        ("rollback-config", "make rollback"),
        ("reload-edge", "make redeploy"),
        ("billing-logs", "make logs"),
        ("billing-test", "cargo nextest run -p blance-pay"),
        ("rotate-session-secret", "keys rotate"),
    ] {
        let output = Command::new("make").arg("--no-print-directory").arg(name).current_dir(root()).output().unwrap();
        let said = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(output.status.success() && said.contains(says), "make {name}: {said}");
    }
}

/// PAR-341: no secret is in this repository, and the file with examples has none either.
#[test]
fn par_341_no_settings_file_key_or_database_is_in_the_repository() {
    let git = |args: &[&str]| {
        let output = Command::new("git").args(args).current_dir(root()).output().unwrap();
        (output.status.success(), String::from_utf8_lossy(&output.stdout).into_owned())
    };
    for path in [".env", "deploy/.env", ".env.production", "data/blance.db", "rclone.conf"] {
        assert!(git(&["check-ignore", "-q", path]).0, "{path} could be committed");
    }
    let (_, all) = git(&["ls-files"]);
    assert!(all.lines().count() > 500);
    let is_secret = |path: &&str| {
        let name = path.rsplit('/').next().unwrap();
        name != ".env.example" && (name.starts_with(".env") || name == "rclone.conf")
            || [".db", ".db-wal", ".db-shm", ".age", ".pem", ".key"].iter().any(|end| name.ends_with(end))
    };
    assert_eq!(all.lines().filter(is_secret).collect::<Vec<_>>(), Vec::<&str>::new());
    for line in read(".env.example").lines().filter(|line| !line.starts_with('#')) {
        let Some((name, value)) = line.split_once('=') else { continue };
        let secret = ["TOKEN", "SECRET", "PASSWORD", "PRIVATE_KEY", "API_KEY", "MASTER_KEYS", "MERCHANT_KEY"];
        assert!(value.is_empty() || !secret.iter().any(|word| name.contains(word)), "{name} has a value");
    }
}

/// PAR-315: who waits how long. nginx hears of a customer who is slow, the server ends everything else, and nothing is ever
/// sent to it a second time, because every request may cost money.
#[test]
fn par_315_nginx_waits_longer_than_the_server_and_repeats_nothing() {
    let edge = bare(&(read("deploy/compose/edge/nginx.conf") + &read("deploy/compose/edge/parts/to-core.conf")));
    let model = bare(&read("deploy/compose/edge/parts/model-api.conf"));
    let live = bare(&read("deploy/compose/edge/parts/live-stream.conf"));
    let says = |text: &str, name: &str| -> Vec<String> {
        let lines = text.lines().map(str::trim).filter(|line| line.split_whitespace().next() == Some(name));
        lines.map(|line| line.trim_end_matches(';').split_whitespace().skip(1).collect::<Vec<_>>().join(" ")).collect()
    };
    for (text, name, value) in [
        (&edge, "proxy_connect_timeout", "2s"),
        (&edge, "client_header_timeout", "15s"),
        (&edge, "client_body_timeout", "60s"),
        (&edge, "proxy_next_upstream", "off"),
        // The longest answer in one piece takes 900 s.
        (&model, "proxy_read_timeout", "920s"),
        (&model, "proxy_buffering", "off"),
        (&model, "proxy_request_buffering", "off"),
        (&live, "proxy_buffering", "off"),
        (&live, "proxy_read_timeout", "920s"),
    ] {
        assert_eq!(says(text, name), [value], "{name}");
    }
    let every = bare(&(read("deploy/compose/edge/api.conf") + &read("deploy/compose/edge/web.conf")));
    assert!(!every.contains("proxy_next_upstream"), "no place makes an exception");
}

/// PAR-344: what has to be set at Cloudflare, or no customer's program and no payment company gets through.
#[test]
fn par_344_the_runbook_says_what_cloudflare_must_not_do() {
    let runbook = read("docs/RUNBOOK.md").replace('*', "");
    for rule in [
        r#""Bot Fight Mode" | off |"#,
        r#"starts with `/api/pay/webhook/` and the method is POST, "Skip" everything"#,
        "Never put Cloudflare Access in front of `api.<domain>`",
    ] {
        assert!(runbook.contains(rule), "{rule}");
    }
}
