//! The machine itself: tailnet, ports, copies, disk.

use std::time::Duration;

use serde_json::Value;

use super::{Look, Verdict};
use crate::backup;
use crate::files::size;
use crate::guard;
use crate::http::Ask;
use crate::notes::Note;
use crate::process::Call;
use crate::time::long;

const HOURS: fn(u64) -> Duration = Duration::from_hours;
/// Ports of our own programs. None of them may be open to all addresses.
const OURS: [&str; 9] = ["80", "443", "3000", "8080", "8081", "8082", "8090", "9090", "9091"];
/// SSH, which Tailscale and the emergency script close to the internet, and Tailscale itself.
const EXPECTED: [&str; 2] = ["tcp/22", "udp/41641"];

/// The output of a program, or nothing when it is missing or fails.
fn said(look: &Look<'_>, program: &str, args: &[&str]) -> Option<String> {
    let call = Call::new(program).args(args.iter().copied()).within(Duration::from_secs(20));
    look.ctl.run.run(&call).ok().filter(crate::process::Output::ok).map(|output| output.text())
}

/// PAR-339
pub fn tailnet(look: &Look<'_>) -> Verdict {
    let json = |args: &[&str]| said(look, "tailscale", args).and_then(|t| serde_json::from_str::<Value>(&t).ok());
    let Some(status) = json(&["status", "--json"]) else {
        return Verdict::fail("Tailscale does not answer.", "sudo systemctl restart tailscaled; sudo tailscale up");
    };
    let serve = json(&["serve", "status", "--json"]).unwrap_or_default();
    let problems = tailnet_problems(&status, &serve, look.ctl.layout.ops_port, &look.settings.host.ops.authority());
    let name = status.pointer("/Self/DNSName").and_then(Value::as_str).unwrap_or_default().trim_end_matches('.');
    let todo = if problems.iter().any(|p| p.contains("funnel")) {
        "At once: sudo tailscale funnel reset".to_owned()
    } else {
        format!("sudo tailscale serve --bg --https=8443 http://127.0.0.1:{}", look.ctl.layout.ops_port)
    };
    Verdict::of(&problems, format!("https://{name}:8443 leads to the operator console, funnel is off"), todo)
}

fn tailnet_problems(status: &Value, serve: &Value, port: u16, ops: &str) -> Vec<String> {
    let mut problems = Vec::new();
    let state = status.get("BackendState").and_then(Value::as_str).unwrap_or("unknown");
    if state != "Running" {
        problems.push(format!("Tailscale is {state}"));
    }
    if serve.get("AllowFunnel").and_then(Value::as_object).is_some_and(|f| f.values().any(|v| v == true)) {
        problems.push("the funnel is on, so this machine is open to the internet".to_owned());
    }
    let to = format!("127.0.0.1:{port}");
    let leads = |handlers: &Value| {
        let handlers = handlers.get("Handlers").and_then(Value::as_object).into_iter().flat_map(|h| h.values());
        handlers.filter_map(|h| h.get("Proxy")?.as_str()).any(|proxy| proxy.contains(&to))
    };
    let web = serve.get("Web").and_then(Value::as_object);
    match web.and_then(|web| web.iter().find(|(name, handlers)| name.ends_with(":8443") && leads(handlers))) {
        None => problems.push(format!("port 8443 of the tailnet does not lead to {to}")),
        Some((name, _)) if name != ops => {
            problems.push(format!("OPS_URL is https://{ops}, but the tailnet serves https://{name}"));
        }
        Some(_) => {}
    }
    problems
}

pub fn backup(look: &Look<'_>) -> Verdict {
    let mut problems = Vec::new();
    let newest = backup::newest(look.ctl).ok().flatten();
    let good = match &newest {
        None => {
            problems.push("there is no copy".to_owned());
            String::new()
        }
        Some(copy) => {
            let age = look.ctl.time.now().since(copy.meta.modified);
            if age > HOURS(25) {
                problems.push(format!("the newest copy is {} old", long(age)));
            }
            format!("{} old, {}", long(age), size(copy.meta.size))
        }
    };
    if let Some(Note { error: Some(error), .. }) = look.notes.get("backup") {
        problems.push(format!("the last run failed: {error}"));
    }
    if !active(look, "blance-backup.timer") {
        problems.push("the nightly timer is not active".to_owned());
    }
    if !problems.is_empty() {
        return Verdict::fail(problems.join("; "), "blancectl backup; systemctl enable --now blance-backup.timer");
    }
    if look.settings.host.offsite.is_none() {
        return Verdict::open(format!("{good}, but only on this machine"), "Set BACKUP_RCLONE_REMOTE in .env");
    }
    Verdict::pass(good)
}

pub fn drill(look: &Look<'_>) -> Verdict {
    let note = look.notes.get("drill");
    let age = note.and_then(|n| n.ok_at).map(|at| look.ctl.time.now().since(at));
    let opened = note.and_then(|n| n.facts.get("opened")).and_then(Value::as_bool).unwrap_or(false);
    match (note.and_then(|n| n.error.as_ref()), age) {
        (Some(error), _) => Verdict::fail(format!("the last drill failed: {error}"), "blancectl drill"),
        (None, None) => Verdict::fail("no copy was ever tried", "blancectl drill"),
        (None, Some(age)) if age > HOURS(8 * 24) => {
            Verdict::fail(format!("the last drill was {} ago", long(age)), "blancectl drill")
        }
        (None, Some(age)) if !opened => Verdict::warn(
            format!("{} ago, but no copy was opened", long(age)),
            "sudo blancectl drill --key-file <private key>, or switch the continuous copy on",
        ),
        (None, Some(age)) => Verdict::pass(format!("a copy was restored and checked {} ago", long(age))),
    }
}

fn active(look: &Look<'_>, unit: &str) -> bool {
    said(look, "systemctl", &["is-active", unit]).as_deref() == Some("active")
}

/// PAR-303, PAR-338: nothing listens on all addresses, and no container publishes one.
pub fn ports(look: &Look<'_>) -> Verdict {
    let Some(sockets) = said(look, "ss", &["-H", "-tuln"]) else {
        return Verdict::fail("ss did not run.", "sudo apt install iproute2");
    };
    let mut problems: Vec<String> = look
        .containers
        .iter()
        .flat_map(|c| c.published.iter().map(move |p| (c, p)))
        .filter(|(_, p)| !p.starts_with("127.0.0.1:"))
        .map(|(c, p)| format!("{} publishes {p}", c.service))
        .collect();
    // Docker opens such a port past every rule of the firewall, whoever started the container.
    let all = said(look, "docker", &["ps", "--format", "{{.Names}}\t{{.Ports}}"]).unwrap_or_default();
    let ours = |name: &str| look.containers.iter().any(|c| c.name == name);
    problems.extend(
        published(&all)
            .into_iter()
            .filter(|(name, _)| !ours(name))
            .map(|(name, port)| format!("the container {name} opens {port}; stop it: sudo docker rm --force {name}")),
    );
    if let Some(edge) = look.container("edge-proxy").filter(|c| !c.published.is_empty()) {
        problems.push(format!("edge-proxy publishes {}", edge.published.join(", ")));
    }
    let open = open_ports(&sockets);
    let ours = |entry: &&String| entry.strip_prefix("tcp/").is_some_and(|port| OURS.contains(&port));
    problems.extend(open.iter().filter(ours).map(|entry| format!("{entry} is open to all addresses")));
    if let Some(rules) = said(look, "iptables", &["-S", "INPUT"]) {
        problems.extend(extra_rules(&rules).into_iter().map(|port| format!("the firewall lets port {port} in")));
    }
    if !problems.is_empty() {
        return Verdict::fail(problems.join("; "), "Stop what listens there: sudo ss -tulpn");
    }
    let known = |entry: &&String| {
        EXPECTED.contains(&entry.as_str()) || look.settings.host.listeners.contains(entry) || ours(entry)
    };
    let strange: Vec<&str> = open.iter().filter(|entry| !known(entry)).map(String::as_str).collect();
    if strange.is_empty() {
        Verdict::pass("only SSH and Tailscale listen on all addresses")
    } else {
        Verdict::warn(
            format!("also open to all addresses: {}", strange.join(", ")),
            "sudo ss -tulpn shows the program. If it is wanted, add it to EXPECTED_WILDCARD_LISTENERS",
        )
    }
}

/// Name and address of every port that a container opens to more than this machine, from `docker ps`.
fn published(list: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for (name, ports) in list.lines().filter_map(|line| line.split_once('\t')) {
        for address in ports.split(", ").filter_map(|port| port.split_once("->")).map(|(address, _)| address) {
            if !address.starts_with("127.") && !address.starts_with("[::1]") {
                found.push((name.to_owned(), address.to_owned()));
            }
        }
    }
    found
}

/// `tcp/22` for every socket that listens on all addresses.
fn open_ports(sockets: &str) -> Vec<String> {
    let mut open: Vec<String> = sockets
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let (kind, local) = (words.next()?, words.nth(3)?);
            let (address, port) = local.rsplit_once(':')?;
            let address = address.split('%').next()?;
            matches!(address, "0.0.0.0" | "*" | "[::]" | "[::ffff:0.0.0.0]").then(|| format!("{kind}/{port}"))
        })
        .collect();
    open.sort();
    open.dedup();
    open
}

/// Ports other than 22 that a rule of the firewall accepts from outside.
fn extra_rules(rules: &str) -> Vec<String> {
    let mut found = Vec::new();
    for rule in
        rules.lines().filter(|r| r.contains("-j ACCEPT") && !r.contains("-i lo") && !r.contains("-i tailscale0"))
    {
        let mut words = rule.split_whitespace();
        while let Some(word) = words.next() {
            if matches!(word, "--dport" | "--dports") {
                found.extend(words.next().unwrap_or_default().split(',').filter(|p| *p != "22").map(str::to_owned));
            }
        }
    }
    found
}

/// Disk, a waiting restart, and units that differ from the kit.
pub fn machine(look: &Look<'_>) -> Verdict {
    let ctl = look.ctl;
    let Ok(space) = ctl.files.space(&ctl.layout.root) else {
        return Verdict::fail("The disk cannot be read.", "df -h");
    };
    let used = 100 - space.free_percent().min(100);
    if used >= 90 {
        return Verdict::fail(format!("the disk is {used} % full"), "docker image prune --all; runbook, disk full");
    }
    let mut notes = Vec::new();
    if used >= 80 {
        notes.push(format!("the disk is {used} % full"));
    }
    if ctl.files.exists("/var/run/reboot-required".as_ref()) {
        notes.push("a security update waits for a restart (quiet hour: sudo reboot)".to_owned());
    }
    notes.extend(changed_units(look));
    if notes.is_empty() {
        Verdict::pass(format!("{used} % of the disk is used, nothing is waiting"))
    } else {
        Verdict::warn(notes.join("; "), "For units: blancectl init; for the disk: docker image prune --all")
    }
}

fn changed_units(look: &Look<'_>) -> Vec<String> {
    let Some(release) = look.state.live_release() else { return Vec::new() };
    let files = &*look.ctl.files;
    let kit = files.list(&look.ctl.kit(release).join("systemd")).unwrap_or_default();
    kit.into_iter()
        .filter(|unit| !unit.meta.folder)
        .filter(|unit| {
            let here = files.read(&look.ctl.layout.units.join(&unit.name)).ok().flatten();
            here != files.read(&unit.path).ok().flatten()
        })
        .map(|unit| format!("{} is not the one of this release", unit.name))
        .collect()
}

/// 35-security.md 12: with a public repository anybody could send work to a runner on this machine.
pub fn runner(look: &Look<'_>) -> Verdict {
    let list = ["list-units", "--all", "--plain", "--no-legend", "actions.runner.*"];
    let units = said(look, "systemctl", &list).unwrap_or_default();
    let Some(unit) = units.split_whitespace().find(|word| word.starts_with("actions.runner.")) else {
        return Verdict::pass("there is no runner on this machine");
    };
    let stop = format!("At once: sudo systemctl disable --now {unit}");
    let property = |name| said(look, "systemctl", &["show", "--property", name, "--value", unit]).unwrap_or_default();
    let user = property("User");
    let groups = said(look, "id", &["-nG", &user]).unwrap_or_default();
    if let Some(why) = too_strong(&user, &groups) {
        return Verdict::fail(format!("A runner is here that could take over the machine: {why}."), stop);
    }
    let folder = property("WorkingDirectory");
    let text = look.ctl.files.text(&std::path::Path::new(&folder).join(".runner")).ok().flatten().unwrap_or_default();
    let config: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or_default();
    let place = config.get("gitHubUrl").and_then(Value::as_str).and_then(|url| url.strip_prefix("https://github.com/"));
    let Some(place) = place.filter(|p| p.split('/').count() == 2) else {
        return Verdict::fail("A runner is here, and it is not known for which repository.", stop);
    };
    // Without a login: a private repository does not exist for strangers.
    match look.ctl.http.send(&Ask::get(format!("https://api.github.com/repos/{place}"))) {
        Ok(answer) if answer.status == 404 => Verdict::pass("a runner is here, and its repository is private"),
        Ok(answer) if answer.status == 200 => Verdict::fail(
            "A runner is here and its repository is public: strangers could run programs on this machine.",
            stop,
        ),
        Ok(answer) => Verdict::warn(
            format!("GitHub answered {}, so it is not known whether the repository is private", answer.status),
            "Run this again later",
        ),
        Err(error) => Verdict::warn(error.what, "Run this again later"),
    }
}

/// Why the user of a runner has more rights than the one command it needs.
fn too_strong(user: &str, groups: &str) -> Option<String> {
    if user != "ghrunner" {
        // One of an earlier installation. Nobody has looked at what it may do.
        return Some(format!("it runs as {}, not as ghrunner", if user.is_empty() { "root" } else { user }));
    }
    let strong =
        groups.split_whitespace().find(|g| matches!(*g, "docker" | "sudo" | "adm" | "root" | "blance" | "lxd"));
    strong.map(|group| format!("ghrunner is in the group {group}"))
}

/// The files that only root may read.
pub fn secrets(look: &Look<'_>) -> Verdict {
    let open: Vec<String> = guard::loose(look.ctl)
        .into_iter()
        .map(|(path, _)| format!("other users of this machine can read or change {}", path.display()))
        .collect();
    Verdict::of(&open, "only root can read them", "blancectl init closes them. Who could log in here meanwhile?")
}

pub fn firewall(look: &Look<'_>) -> Verdict {
    match guard::firewall(look.ctl) {
        Ok(()) => Verdict::pass("our rules and those of Docker are in place"),
        Err(error) => Verdict::trouble(&error, "sudo blance-firewall apply"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports_of_foreign_containers_are_found() {
        let list =
            "open\t0.0.0.0:8999->80/tcp, [::]:8999->80/tcp\nmine\t127.0.0.1:8082->8082/tcp\nquiet\t80/tcp\nnone\t";
        let found: Vec<String> = published(list).into_iter().map(|(name, port)| format!("{name} {port}")).collect();
        assert_eq!(found, ["open 0.0.0.0:8999", "open [::]:8999"]);
    }

    #[test]
    fn a_runner_with_rights_is_found() {
        assert_eq!(too_strong("ghrunner", "ghrunner"), None);
        assert!(too_strong("ghrunner", "ghrunner docker").unwrap().contains("docker"));
        assert!(too_strong("ghold", "ghold").unwrap().contains("ghold"));
        assert!(too_strong("", "").unwrap().contains("root"));
    }

    #[test]
    fn only_sockets_on_all_addresses_count() {
        let text = "tcp LISTEN 0 4096 127.0.0.1:8082 0.0.0.0:*\ntcp LISTEN 0 128 0.0.0.0:22 0.0.0.0:*\n\
                    tcp LISTEN 0 128 [::]:22 [::]:*\nudp UNCONN 0 0 0.0.0.0%eth0:68 0.0.0.0:*\n\
                    tcp LISTEN 0 1 100.64.0.1:8443 0.0.0.0:*\ntcp LISTEN 0 1 *:9100 *:*";
        assert_eq!(open_ports(text), ["tcp/22", "tcp/9100", "udp/68"]);
    }

    #[test]
    fn firewall_rules_for_other_ports_are_found() {
        let rules = "-P INPUT DROP\n-A INPUT -p tcp -m state --state NEW -m tcp --dport 22 -j ACCEPT\n\
                     -A INPUT -p tcp -m multiport --dports 22,443 -j ACCEPT\n-A INPUT -i tailscale0 -p tcp --dport 80 -j ACCEPT\n\
                     -A INPUT -p tcp --dport 25 -j REJECT";
        assert_eq!(extra_rules(rules), ["443"]);
    }

    /// PAR-339
    #[test]
    fn the_funnel_is_never_missed() {
        let status = serde_json::json!({ "BackendState": "Running" });
        let serve = |funnel: bool| {
            serde_json::json!({
                "Web": { "box.tail1.ts.net:8443": { "Handlers": { "/": { "Proxy": "http://127.0.0.1:8082" } } } },
                "AllowFunnel": { "box.tail1.ts.net:8443": funnel }
            })
        };
        assert!(tailnet_problems(&status, &serve(false), 8082, "box.tail1.ts.net:8443").is_empty());
        assert!(tailnet_problems(&status, &serve(true), 8082, "box.tail1.ts.net:8443")[0].contains("funnel"));
        assert!(tailnet_problems(&status, &serve(false), 8082, "other:8443")[0].contains("OPS_URL"));
        assert!(tailnet_problems(&status, &Value::Null, 8082, "x")[0].contains("does not lead"));
        assert!(tailnet_problems(&Value::Null, &serve(false), 8082, "box.tail1.ts.net:8443")[0].contains("unknown"));
    }
}
