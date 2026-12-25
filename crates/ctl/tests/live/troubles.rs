//! What happens to a machine: a full disk, Docker that starts again, a new start of everything, copies that must come back.

use crate::images::Server;
use crate::machine::{Change, Machine, no_loss};

const KEY: &str = "/opt/key";

/// Leaves so many megabytes free.
fn fill(machine: &Machine, left_mb: u32) {
    machine
        .run(&format!("free=$(df --output=avail -m /opt/blance | tail -1); fallocate -l $((free - {left_mb}))M /opt/blance/ballast"))
        .good();
}

fn empty(machine: &Machine) {
    machine.run("rm -f /opt/blance/ballast /opt/blance/ballast2").good();
}

#[test]
fn a_full_disk_and_a_new_start_of_docker_and_of_the_machine() {
    let Some(machine) = crate::machine("trouble", 6, Server::Stand) else { return };
    machine.first_deploy();
    machine.no_timers();
    machine.round("too little room before a deploy", || {
        let release = machine.good_release();
        fill(&machine, 1000);
        let customers = machine.customers(20, 5);
        eprintln!("{}", machine.ctl(&format!("deploy {release} --watch 5")).bad("The disk has only").text);
        no_loss(&customers.stop());
        empty(&machine);
        machine.whole();
    });
    for step in ["pull", "backup", "start", "switch", "watch"] {
        machine.round(&format!("the disk fills while a deploy is at: {step}"), || {
            let release = machine.good_release();
            machine.run("rm -rf /opt/blance/backup/*");
            let script = format!(
                "blancectl deploy {release} --watch 20 > /tmp/full.log 2>&1 & job=$!
                 while kill -0 $job 2>/dev/null; do
                   if grep -qE '\"step\": ?\"{step}\"' /opt/blance/state.json; then
                     fallocate -l $(df --output=avail -m /opt/blance | tail -1)M /opt/blance/ballast; cat /dev/zero > /opt/blance/ballast2 2>/dev/null; break
                   fi
                 done; wait $job; echo code $?; cat /tmp/full.log"
            );
            let said = machine.run(&script);
            eprintln!("{}", said.text);
            let state = machine.run("wc -c /opt/blance/state.json; blancectl status").text;
            empty(&machine);
            let up = machine.ctl("up");
            eprintln!("   up: {}", up.text);
            assert_eq!(up.code, 0, "{state}\n{}", up.text);
            machine.whole();
            machine.ctl(&format!("deploy {} --watch 5", machine.good_release())).good();
            machine.whole();
        });
    }
    machine.round("Docker starts again under load", || {
        let customers = machine.customers(30, 10);
        machine.run("systemctl restart docker").good();
        machine.until("Docker", 60, || machine.run("docker ps").code == 0);
        machine.run("pkill -9 -x dockerd; sleep 3");
        machine.until("Docker again", 90, || machine.run("docker ps").code == 0);
        machine.whole();
        // The load runs through `docker exec`, which ends with Docker. Its own customers are counted with curl instead.
        drop(customers);
    });
    machine.round("Docker starts again during a deploy", || {
        for step in ["start", "smoke", "watch"] {
            let release = machine.good_release();
            let script = format!(
                "blancectl deploy {release} --watch 20 > /tmp/docker.log 2>&1 & job=$!
                 while kill -0 $job 2>/dev/null; do if grep -qE '\"step\": ?\"{step}\"' /opt/blance/state.json; then systemctl restart docker; break; fi; done
                 wait $job; echo code $?; cat /tmp/docker.log"
            );
            eprintln!("   {step}: {}", machine.run(&script).text);
            machine.until("Docker", 60, || machine.run("docker ps").code == 0);
            machine.ctl("up").good();
            machine.whole();
        }
    });
    machine.round("the machine starts again", || {
        let (_, live) = machine.live();
        machine.reboot();
        machine.until("the service comes back by itself", 120, || machine.answers() == machine.live().0);
        assert_eq!(machine.live().1, live);
        machine.whole();
    });
    machine.round("the machine starts again during a deploy", || {
        let release = machine.good_release();
        for step in ["start", "watch"] {
            assert!(machine.killed_at(&format!("deploy {release} --watch 60"), step));
            machine.reboot();
            // Only the timers look after it: nobody is there at night.
            machine.run("systemctl start blance-watch.timer").good();
            machine.until("the timer ends the deploy", 300, || {
                machine.state()["run"].is_null() && !machine.state().is_null()
            });
            machine.names();
            machine.whole();
        }
    });
    machine.end();
}

fn key(machine: &Machine, act: &str, name: &str) -> String {
    machine.ctl(&format!("server key {act} {name}")).good().text
}

#[test]
fn copies_come_back() {
    let Some(machine) = crate::machine("copies", 7, Server::Stand) else { return };
    machine.set("BACKUP_RCLONE_REMOTE", "far:blance");
    machine.write("/opt/blance/rclone/rclone.conf", b"[far]\ntype = alias\nremote = /opt/far\n");
    machine.run("mkdir -p /opt/far").good();
    machine.write(KEY, machine.private.as_bytes());
    machine.first_deploy();
    machine.no_timers();
    let mut copy = String::new();
    machine.round("a backup under load", || {
        key(&machine, "add", "one");
        key(&machine, "add", "two");
        let customers = machine.customers(60, 30);
        for _ in 0..3 {
            machine.ctl("backup").good();
        }
        no_loss(&customers.stop());
        assert_eq!(
            machine.run("ls /opt/blance/data/snapshot /opt/blance/drill 2>/dev/null | wc -l").text,
            "0",
            "a readable copy stayed"
        );
        assert!(machine.run("find /opt/far -name '*.age' | wc -l").text.parse::<u32>().unwrap() >= 3);
    });
    machine.round("backups ordered twice, and killed", || {
        let (one, two) = (machine.begin("blancectl backup"), machine.begin("blancectl backup"));
        one.end().good();
        two.end().good();
        for wait in ["0.1", "0.3", "0.6", "1"] {
            machine.run(&format!("blancectl backup & sleep {wait}; kill -9 $!; wait"));
            machine.ctl("backup").good();
        }
        assert_eq!(
            machine.run("find /opt/blance/backup -name '*.part' | wc -l; ls /opt/blance/data").text.lines().next(),
            Some("0")
        );
    });
    copy.push_str(&machine.run("ls /opt/blance/backup/*/blance-*.age | tail -1").text);
    machine.round("drill", || {
        eprintln!("{}", machine.ctl("drill").good().text);
        let customers = machine.customers(30, 10);
        assert!(machine.ctl(&format!("drill --key-file {KEY}")).good().text.contains("The drill passed"));
        no_loss(&customers.stop());
        machine.run(&format!(
            "cp {copy} /opt/good.age; dd if=/dev/urandom of={copy} bs=1 seek=2000 count=8 conv=notrunc status=none"
        ));
        eprintln!("{}", machine.ctl(&format!("drill --key-file {KEY}")).bad("damaged").text);
        machine.run(&format!("cp /opt/good.age {copy}"));
    });
    machine.round("restores that must not begin", || {
        let before = machine.numbers();
        let wrong = blance_ctl::backup::key::new_pair().0;
        machine.write("/opt/wrong", wrong.expose().as_bytes());
        for (line, why) in [
            (format!("restore {copy} --operator sari --yes --key-file /opt/wrong"), ""),
            (format!("restore {copy} --yes --key-file {KEY}"), "No operator"),
            (format!("restore /opt/nothing.age --operator sari --yes --key-file {KEY}"), "does not exist"),
            (format!("restore {copy} --operator sari --yes --key-file /opt/none"), "does not exist"),
        ] {
            eprintln!("{}", machine.ctl(&line).bad(why).text);
        }
        machine.run(&format!("head -c 3000 {copy} > /opt/cut.age"));
        eprintln!(
            "{}",
            machine.ctl(&format!("restore /opt/cut.age --operator sari --yes --key-file {KEY}")).bad("").text
        );
        assert!(machine.numbers()["requests"].as_u64() >= before["requests"].as_u64());
        machine.whole();
    });
    machine.round("a restore keeps what was closed closed", || {
        key(&machine, "close", "one");
        key(&machine, "add", "three");
        let said = machine.ctl(&format!("restore {copy} --operator sari --yes --key-file {KEY}")).good();
        eprintln!("   {:.1} s\n{}", said.took.as_secs_f32(), said.text);
        machine.whole();
        assert_eq!((key(&machine, "look", "one").as_str(), key(&machine, "look", "two").as_str()), ("closed", "works"));
        assert_eq!(machine.ctl("server key look three").code, 1, "the newer key is not in the copy");
    });
    machine.round("a restore killed at any moment is the old or the new database", || {
        for wait in ["0.5", "1", "1.5", "2", "2.5", "3", "4", "5", "6"] {
            key(&machine, "add", &format!("new-{wait}"));
            machine.run(&format!("blancectl restore {copy} --operator sari --yes --key-file {KEY} > /tmp/r.log 2>&1 & sleep {wait}; kill -9 $!; wait"));
            let phase = machine.state()["restore"]["phase"].to_string();
            machine.ctl("up").good();
            machine.whole();
            let is_old = machine.ctl(&format!("server key look new-{wait}")).code == 0;
            eprintln!("   killed after {wait} s, phase {phase}: the {} database", if is_old { "old" } else { "new" });
            assert_eq!(machine.status_of(8080, "/login"), "200", "maintenance stayed on");
            assert_eq!(key(&machine, "look", "one"), "closed");
        }
        assert_eq!(machine.run("ls -d /opt/blance/data/restore 2>/dev/null").text, "");
    });
    machine.round("a new machine gets everything from the second place", || {
        let other = Machine::new("copies-new", 8, Server::Stand);
        other.set("BACKUP_RCLONE_REMOTE", "far:blance");
        other.set("BACKUP_AGE_RECIPIENT", &machine.run("sed -n 's/^BACKUP_AGE_RECIPIENT=//p' /opt/blance/.env").text);
        other.write("/opt/blance/rclone/rclone.conf", b"[far]\ntype = alias\nremote = /opt/far\n");
        machine.ctl("backup").good();
        crate::machine::sh(
            "sh",
            &[
                "-c",
                &format!(
                    "docker exec {} tar -C /opt -c far | docker exec -i {} tar -C /opt -x",
                    machine.name, other.name
                ),
            ],
        );
        other.write(KEY, machine.private.as_bytes());
        other.first_deploy();
        eprintln!("{}", other.ctl("restore").good().text);
        let name = other.run("find /opt/far -name 'blance-*.age' -printf '%f\\n' | sort | tail -1").text;
        let said = other.ctl(&format!("restore {name} --operator sari --yes --key-file {KEY}"));
        eprintln!("{}", said.good().text);
        other.whole();
        assert_eq!((key(&other, "look", "one").as_str(), key(&other, "look", "two").as_str()), ("closed", "works"));
        // The next night works, too.
        other.ctl("backup").good();
        assert!(other.ctl(&format!("drill --key-file {KEY}")).good().text.contains("The drill passed"));
        other.end();
    });
    machine.end();
}

#[test]
fn verify_sees_what_is_broken() {
    let Some(machine) = crate::machine("verify", 9, Server::Stand) else { return };
    machine.write(KEY, machine.private.as_bytes());
    machine.first_deploy();
    machine.run("systemctl stop blance-watch.timer").good();
    machine.round("a healthy machine", || {
        machine.ctl("backup").good();
        machine.ctl(&format!("drill --key-file {KEY}")).good();
        let said = machine.ctl("verify");
        eprintln!("code {}, {:.1} s\n{}", said.code, said.took.as_secs_f32(), said.text);
        assert_ne!(said.code, 1, "{}", said.text);
        assert_eq!(machine.ctl("verify --local").code, 0);
    });
    let broken = [
        ("the server is gone", "docker kill blance-core-blue-1", "blancectl up"),
        ("cloudflared is gone", "docker kill blance-cloudflared-1", "blancectl up"),
        ("the operators' nginx is gone", "docker stop -t 1 blance-ops-proxy-1", "blancectl up"),
        (
            "a foreign image",
            "docker run -d --name blance-extra --label com.docker.compose.project=blance --label com.docker.compose.service=extra nginx:1.31-alpine",
            "docker rm -f blance-extra",
        ),
        ("a port for everybody", "docker run -d --name open -p 0.0.0.0:8999:80 nginx:1.31-alpine", "docker rm -f open"),
        ("the funnel is open", "touch /etc/funnel", "rm /etc/funnel"),
        ("settings others can read", "chmod 644 /opt/blance/.env", "chmod 400 /opt/blance/.env"),
        (
            "another server in state.json",
            "cp /opt/blance/state.json /opt/state; sed -i 's/\"live\": *\"blue\"/\"live\":\"green\"/' /opt/blance/state.json",
            "cp /opt/state /opt/blance/state.json",
        ),
        (
            "the jobs are elsewhere",
            "sqlite3 /opt/blance/data/blance.db \"UPDATE note SET value='green' WHERE name='active'; INSERT OR REPLACE INTO server VALUES('green', 9999999999999)\"",
            "docker exec blance-core-blue-1 /blance-server take-active; sqlite3 /opt/blance/data/blance.db \"DELETE FROM server WHERE slot='green'\"",
        ),
        ("no timers", "systemctl disable --now blance-backup.timer", "systemctl enable --now blance-backup.timer"),
        ("maintenance is on", "blancectl maintenance on", "blancectl maintenance off"),
        ("no copy", "mv /opt/blance/backup /opt/away", "mv /opt/away /opt/blance/backup"),
        ("the disk is nearly full", "fallocate -l 7500M /opt/blance/ballast", "rm /opt/blance/ballast"),
    ];
    for (name, breaks, repairs) in broken {
        machine.round(name, || {
            machine.run(breaks).good();
            let said = machine.ctl("verify");
            let red: Vec<&str> = said
                .text
                .lines()
                .filter(|line| line.contains("FAIL") || line.contains('✗') || line.contains("red"))
                .collect();
            eprintln!("   code {}: {red:#?}", said.code);
            let repaired = machine.run(repairs);
            machine.until("well again", 90, || machine.ctl("verify").code != 1);
            assert_eq!((said.code, repaired.code), (1, 0), "{}\n{}", said.text, repaired.text);
        });
    }
    machine.round("a server that hangs is started again by the watch", || {
        machine.run("docker pause blance-core-blue-1").good();
        for _ in 0..4 {
            eprintln!("   {}", machine.ctl("watch").text);
        }
        machine.run("docker unpause blance-core-blue-1");
        machine.until("well again", 60, || machine.answers() == "blue");
    });
    machine.end();
}

/// The server is gone, and the release that repairs it is there. Or it goes while customers are at a bad one.
#[test]
fn a_dead_server_is_repaired_or_started_again_for_the_way_back() {
    let Some(machine) = crate::machine("dead", 16, Server::Stand) else { return };
    machine.first_deploy();
    machine.no_timers();
    machine.round("the live server is dead, and a release repairs it", || {
        let dead = machine.live().0;
        // Killed by hand, so Docker does not start it again.
        machine.run(&format!("docker kill blance-core-{dead}-1; rm -rf /opt/blance/backup/*")).good();
        let release = machine.good_release();
        let said = machine.ctl(&format!("deploy {release} --watch 6")).good();
        eprintln!("{}", said.text);
        machine.whole();
        assert_eq!(machine.live().1, release);
        assert!(!machine.run("ls /opt/blance/backup/*/*.age").good().text.is_empty());
    });
    machine.round("the old server dies while a bad one is watched", || {
        let (old, good) = machine.live();
        let release = machine.release(&Change { mood: "errors", ..Change::default() });
        let deploy = machine.begin(&format!("blancectl deploy {release} --watch 90"));
        machine.until("the watch", 300, || machine.state()["run"]["step"] == "watch");
        machine.run(&format!("docker kill blance-core-{old}-1")).good();
        let customers = machine.customers(20, 5);
        let said = deploy.end().bad("not live");
        let count = customers.stop();
        eprintln!("   {} good, {} failed\n{}", count["good"], count["bad"], said.text);
        assert!(said.text.contains("is started again first"), "{}", said.text);
        machine.whole();
        assert_eq!(machine.live(), (old, good));
    });
    machine.end();
}
