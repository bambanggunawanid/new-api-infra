//! The same with the real server. The stand-in is only for faults that the real one cannot show.

use crate::images::Server;
use crate::machine::{Change, Machine, no_loss};

const KEY: &str = "/opt/key";

#[test]
fn the_real_server_from_an_empty_folder_to_a_restore() {
    let Some(machine) = crate::machine("real", 10, Server::Real) else { return };
    machine.set("VERIFY_API_KEY", "");
    machine.set("VERIFY_MODEL", "");
    machine.write(KEY, machine.private.as_bytes());
    machine.round("first start on an empty folder", || {
        let digest = machine.good_release();
        machine.ctl("init").good();
        let said = machine.ctl(&format!("deploy {digest} --watch 5")).good();
        eprintln!("   {:.1} s\n{}", said.took.as_secs_f32(), said.text);
        machine.names();
        machine.whole_real();
        eprintln!("{}", machine.ctl("status").good().text);
    });
    machine.round("verify", || {
        let said = machine.ctl("verify --local");
        eprintln!("   code {}\n{}\n{}", said.code, said.text, machine.ctl("verify").text);
        assert_eq!(said.code, 0, "a healthy machine is not green");
    });
    machine.round("an operator, a switch, a backup, a drill", || {
        eprintln!("{}", machine.ctl("server operator invite sari").good().text);
        machine.ctl("backup").good();
        let said = machine.ctl(&format!("drill --key-file {KEY}")).good();
        assert!(said.text.contains("The drill passed"), "{}", said.text);
        machine.ctl("server operator invite budi --role staff").good();
        eprintln!("{}", machine.ctl("server doctor --json").good().text);
    });
    machine.round("another release, the same release, and back, while people look at the website", || {
        let visitors = machine.visitors(20, "/login");
        machine.ctl(&format!("deploy {} --watch 5", machine.good_release())).good();
        machine.whole_real();
        machine.ctl("deploy --same --watch 5").good();
        machine.whole_real();
        let said = machine.ctl("rollback --watch 5").good();
        eprintln!("   rollback {:.1} s", said.took.as_secs_f32());
        no_loss(&visitors.stop());
        machine.whole_real();
    });
    machine.round("restore", || {
        let copy = machine.run("ls /opt/blance/backup/*/blance-*.age | head -1").text;
        machine.ctl("server switch set country SG --reason test").good();
        let said = machine.ctl(&format!("restore {copy} --operator sari --yes --key-file {KEY}")).good();
        eprintln!("   {:.1} s\n{}", said.took.as_secs_f32(), said.text);
        // The copy may come from a time when the other slot was live.
        let jobs = || {
            let (slot, _) = machine.live();
            let facts = machine.run(&format!("docker exec blance-core-{slot}-1 /blance-server probe facts")).text;
            facts.contains(&format!("\"active_slot\":\"{slot}\""))
        };
        let begin = std::time::Instant::now();
        machine.until("the live server does the jobs", 180, jobs);
        let waited = begin.elapsed().as_secs();
        eprintln!("   the live server had the jobs after {waited} s");
        if waited > 10 {
            machine.fault(format!("## jobs after a restore\nnobody did them for {waited} s"));
        }
        machine.whole_real();
        let (operators, switches) =
            (machine.ctl("server operator list").good().text, machine.ctl("server switch list").good().text);
        eprintln!("{operators}\n{switches}");
        assert!(!operators.contains("budi"), "budi came after the copy");
        assert!(switches.contains("SG") && switches.contains("all"), "the journal was replayed and selling is stopped");
        machine.ctl("server switch lift all --reason done").good();
    });
    machine.round("the settings", || {
        let before = machine.live();
        machine.set("MAIL_MODE", "pigeon");
        eprintln!("{}", machine.ctl("env check").text);
        assert_ne!(machine.ctl("deploy --same --watch 5").code, 0);
        machine.run("sed -i '/MAIL_MODE/d' /opt/blance/.env").good();
        machine.set("CORE_MASTER_KEYS", &format!("1:{}", data_encoding::BASE64.encode(&[9; 32])));
        let said = machine.ctl("deploy --same --watch 5");
        eprintln!("another master key: {}", said.text);
        assert_ne!(said.code, 0);
        machine.set("CORE_MASTER_KEYS", &format!("1:{}", data_encoding::BASE64.encode(&[1; 32])));
        assert_eq!(machine.live(), before);
        machine.whole_real();
    });
    machine.round("down and up, and the machine starts again", || {
        machine.ctl("down").good();
        machine.ctl("up").good();
        machine.whole_real();
        machine.reboot();
        machine.until("the service", 120, || machine.status_of(8080, "/login") == "200");
        machine.whole_real();
        assert_eq!(machine.ctl("server doctor").code, 0);
    });
    machine.end();
}

#[test]
fn a_new_machine_keeps_closed_what_was_closed_and_cut_audit_lines_are_seen() {
    let Some(machine) = crate::machine("old", 12, Server::Real) else { return };
    let no_model = |machine: &Machine| ["VERIFY_API_KEY", "VERIFY_MODEL"].map(|name| machine.set(name, ""));
    let far = b"[far]\ntype = alias\nremote = /opt/far\n";
    no_model(&machine);
    machine.set("BACKUP_RCLONE_REMOTE", "far:blance");
    machine.write("/opt/blance/rclone/rclone.conf", far);
    machine.run("mkdir -p /opt/far").good();
    machine.write(KEY, machine.private.as_bytes());
    machine.first_deploy();
    machine.ctl("server operator invite sari").good();
    machine.ctl("backup").good();
    let first = machine.run("ls /opt/blance/backup/*/blance-*.age | tail -1 | xargs basename").text;
    std::thread::sleep(std::time::Duration::from_secs(2));
    machine.ctl("server switch set country SG --reason test").good();
    machine.ctl("backup").good();
    for (name, count_too) in
        [("the last audit line was cut off", false), ("the last audit line was cut off with care", true)]
    {
        machine.round(name, || {
            machine.ctl("server operator invite mallory").good();
            machine.ctl("backup").good();
            machine.run("cp -a /opt/blance/data /opt/whole").good();
            eprintln!("   before: {}", machine.ctl("server doctor --json").good().text);
            let count = if count_too { "UPDATE sqlite_sequence SET seq = seq - 1 WHERE name = 'audit_log';" } else { "" };
            let cut = "DROP TRIGGER audit_no_delete; DELETE FROM audit_log WHERE id = (SELECT max(id) FROM audit_log);";
            machine.run(&format!("sqlite3 -bail -cmd '.timeout 30000' /opt/blance/data/blance.db \"{cut}{count}\"")).good();
            eprintln!("   after:  {}", machine.ctl("server doctor --json").text);
            let backup = machine.ctl("backup");
            let verify = machine.ctl("verify --local");
            // No copy is fresh enough now, as on most days.
            machine.run("mv /opt/blance/backup /opt/kept-backup").good();
            let deploy = machine.ctl(&format!("deploy {} --watch 5", machine.good_release()));
            let forced = machine.ctl(&format!("deploy {} --watch 5 --accept-faults", machine.good_release()));
            assert_eq!(forced.code, 0, "a release that repairs it must get through: {}", forced.text);
            machine.run("rm -rf /opt/blance/backup; mv /opt/kept-backup /opt/blance/backup").good();
            eprintln!("   backup {}: {}\n   deploy {}: {}", backup.code, backup.text, deploy.code, deploy.text);
            // As it was, for what comes next.
            machine.run("docker kill $(docker ps -q --filter name=blance-core); rm -rf /opt/blance/data && cp -a /opt/whole /opt/blance/data && rm -r /opt/whole").good();
            machine.ctl("up").good();
            for said in [&backup, &verify, &deploy] {
                assert_eq!(said.code, 1, "{}", said.text);
                assert!(said.text.contains("audit"), "nobody noticed that the last audit line is gone: {}", said.text);
            }
            assert!(backup.text.contains("The copy is kept"), "{}", backup.text);
        });
    }
    machine.round("a journal that is damaged in the second place", || {
        machine.run("for f in $(find /opt/blance/backup /opt/far -name 'journal-*'); do cp $f /opt/kept-$(basename $f); head -c 100 /dev/urandom > $f; done").good();
        let drill = machine.ctl(&format!("drill --key-file {KEY}"));
        machine.run("for f in $(find /opt/blance/backup /opt/far -name 'journal-*'); do cp /opt/kept-$(basename $f) $f; done").good();
        assert_eq!(drill.code, 1, "{}", drill.text);
    });
    for (number, touched) in [(13, false), (14, true)] {
        machine.round(if touched { "a new machine where a switch was set first" } else { "a new machine" }, || {
            let other = Machine::new("new", number, Server::Real);
            no_model(&other);
            other.set("BACKUP_RCLONE_REMOTE", "far:blance");
            other.write("/opt/blance/rclone/rclone.conf", far);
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
            if touched {
                // Careful people stop selling before they begin.
                other.ctl("server switch set all --reason restore").good();
            }
            let said = other.ctl(&format!("restore {first} --operator sari --yes --key-file {KEY}"));
            eprintln!("{}", said.good().text);
            other.whole_real();
            let switches = other.ctl("server switch list").good().text;
            eprintln!("{switches}\n{}", other.run("cat /opt/blance/journal/closed.jsonl").text);
            assert!(switches.contains("SG"), "what was closed after the copy is open again: {switches}");
            other.end();
        });
    }
    machine.end();
}

#[test]
fn the_real_server_loses_nothing_while_releases_change() {
    let Some(mut machine) = crate::machine("load", 11, Server::Open) else { return };
    machine.furnish_model(crate::seed::database());
    let machine = machine;
    machine.write(KEY, machine.private.as_bytes());
    machine.round("first deploy with a customer in the database", || {
        eprintln!("{}", machine.first_deploy());
        machine.whole_real();
    });
    let booked = || {
        machine.run("sqlite3 'file:/opt/blance/data/blance.db?mode=ro' 'SELECT state, count(*) FROM requests GROUP BY state'").text
    };
    machine.round("ten releases under load", || {
        let releases: Vec<String> = (0..10).map(|_| machine.good_release()).collect();
        let customers = machine.customers(60, 30);
        for release in &releases {
            let said = machine.ctl(&format!("deploy {release} --watch 6"));
            eprintln!("   deploy took {:.1} s", said.took.as_secs_f32());
            said.good();
            machine.whole_real();
        }
        let count = customers.stop();
        eprintln!("   booked: {}", booked().replace('\n', ", "));
        no_loss(&count);
    });
    machine.round("back, a copy, a drill and the same release under load", || {
        let customers = machine.customers(60, 30);
        machine.ctl("rollback --watch 6").good();
        machine.ctl("backup").good();
        machine.ctl(&format!("drill --key-file {KEY}")).good();
        machine.ctl("deploy --same --watch 6").good();
        machine.whole_real();
        no_loss(&customers.stop());
        eprintln!("{}", machine.ctl("server doctor --json").good().text);
    });
    machine.round("killed under load", || {
        machine.no_timers();
        let customers = machine.customers(60, 30);
        for step in ["start", "smoke", "switch", "jobs", "watch"] {
            assert!(machine.killed_at(&format!("deploy {} --watch 20", machine.good_release()), step), "{step}");
            let said = machine.ctl("up").good();
            eprintln!("   {step}: up {:.1} s", said.took.as_secs_f32());
            machine.whole_real();
        }
        no_loss(&customers.stop());
        assert_eq!(machine.ctl("server doctor").code, 0);
    });
    machine.round("a compose file that changes nginx", || {
        let change = Change {
            kit: &[("compose/compose.yml", "\n  mem_limit: 512m", "\n  mem_limit: 500m")],
            ..Change::default()
        };
        let release = machine.release(&change);
        let customers = machine.customers(60, 30);
        machine.ctl(&format!("deploy {release} --infra --watch 6")).good();
        let count = customers.stop();
        eprintln!(
            "   nobody answered for {} ms, {} failed, {} cut",
            count["silence_ms"], count["bad"], count["streams_cut"]
        );
        machine.whole_real();
        eprintln!("   booked: {}", booked().replace('\n', ", "));
    });
    machine.end();
}
