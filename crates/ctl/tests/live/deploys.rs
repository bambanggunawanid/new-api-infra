//! Releases that are good, bad, interrupted, unsigned or ordered twice.

use crate::images::{OTHER_NGINX, Server};
use crate::machine::{Change, no_loss};

fn bad(mood: &str) -> Change<'_> {
    Change { mood, ..Change::default() }
}

#[test]
fn a_first_start_on_an_empty_folder_and_ten_releases_under_load() {
    let Some(machine) = crate::machine("ten", 1, Server::Stand) else { return };
    machine.round("orders before the first deploy", || {
        machine.ctl("up").bad("Nothing was deployed");
        machine.ctl("rollback").bad("no earlier release");
        machine.ctl("backup").bad("Nothing runs");
        machine.ctl("status").good();
    });
    machine.round("first start", || {
        machine.first_deploy();
        machine.whole();
    });
    machine.round("ten releases", || {
        let releases: Vec<String> = (0..10).map(|_| machine.good_release()).collect();
        let customers = machine.customers(60, 30);
        for release in &releases {
            let said = machine.ctl(&format!("deploy {release} --watch 6")).good();
            eprintln!("   deploy took {:.1} s", said.took.as_secs_f32());
            machine.whole();
        }
        no_loss(&customers.stop());
    });
    machine.round("rollback after the watch", || {
        let before = machine.live().1;
        let customers = machine.customers(30, 10);
        let said = machine.ctl("rollback --watch 6").good();
        eprintln!("   rollback took {:.1} s", said.took.as_secs_f32());
        machine.whole();
        assert_ne!(machine.live().1, before);
        no_loss(&customers.stop());
    });
    machine.round("rollback while it is watched", || {
        let before = machine.live().1;
        let release = machine.good_release();
        let customers = machine.customers(30, 10);
        let deploy = machine.begin(&format!("blancectl deploy {release} --watch 120"));
        machine.until("the watch", 300, || machine.state()["run"]["step"] == "watch");
        machine.ctl("rollback").good();
        let said = deploy.end();
        assert_eq!(said.code, 1, "{}", said.text);
        machine.whole();
        assert_eq!(machine.live().1, before);
        no_loss(&customers.stop());
    });
    machine.end();
}

#[test]
fn a_bad_release_never_stays() {
    let Some(machine) = crate::machine("bad", 2, Server::Stand) else { return };
    let good = machine.first_deploy();
    // Before customers reach it, nobody may notice anything.
    for mood in ["exit", "hang", "unready", "no-form", "unhealthy", "no-answer", "too-old"] {
        machine.round(mood, || {
            let release = machine.release(&bad(mood));
            let customers = machine.customers(20, 5);
            let said = machine.ctl(&format!("deploy {release} --watch 6")).bad("not live");
            eprintln!("   {:.1} s\n{}", said.took.as_secs_f32(), said.text);
            no_loss(&customers.stop());
            machine.whole();
            assert_eq!(machine.live().1, good);
        });
    }
    // These show only with customers. How many are hit is counted; the old version must come back by itself.
    for mood in ["no-jobs", "errors", "some-errors", "busy"] {
        machine.round(mood, || {
            let release = machine.release(&bad(mood));
            let customers = machine.customers(20, 5);
            let said = machine.ctl(&format!("deploy {release} --watch 40"));
            let count = customers.stop();
            eprintln!(
                "   {:.1} s, {} good, {} failed, {} streams cut\n{}",
                said.took.as_secs_f32(),
                count["good"],
                count["bad"],
                count["streams_cut"],
                said.text
            );
            if machine.live().1 != good {
                // Does anything else tell the owner?
                let (watch, verify) = (machine.ctl("watch"), machine.ctl("verify --local"));
                eprintln!(
                    "   IT STAYED\n   watch: {} {}\n   verify: {} {}",
                    watch.code, watch.text, verify.code, verify.text
                );
                machine.ctl("rollback --watch 5").good();
                panic!("the bad release stayed\n{}", said.text);
            }
            machine.whole();
        });
    }
    machine.round("a server that does not stop when it is told", || {
        let stubborn = machine.release(&bad("stubborn"));
        machine.ctl(&format!("deploy {stubborn} --watch 6")).good();
        let next = machine.good_release();
        machine.ctl(&format!("deploy {next} --watch 6")).good();
        let said = machine.ctl("rollback --watch 6");
        eprintln!("   {:.1} s, {}", said.took.as_secs_f32(), said.text);
        said.good();
        machine.whole();
    });
    machine.end();
}

/// What a small shop sees at night: few customers, and a release that fails all of them, or that dies a little later.
#[test]
fn a_release_that_shows_its_fault_late() {
    let Some(machine) = crate::machine("late", 15, Server::Stand) else { return };
    let good = machine.first_deploy();
    machine.no_timers();
    for mood in ["errors", "busy"] {
        machine.round(&format!("{mood}, and one customer every three seconds"), || {
            let release = machine.release(&bad(mood));
            let ask = "docker exec blance-edge-proxy-1 curl -s -o /dev/null -w '%{http_code} ' -X POST -H 'Host: api.shop.test' -d \"n-$RANDOM$RANDOM\" http://127.0.0.1/v1/do";
            // The same customer was served before.
            assert!(machine.run(&format!("{ask}; {ask}")).text.contains("200 200"));
            let deploy = machine.begin(&format!("blancectl deploy {release} --watch 45"));
            machine.until("the watch", 300, || machine.state()["run"]["step"] == "watch");
            let codes = machine.run(&format!("for n in $(seq 13); do {ask}; sleep 3; done")).text;
            let said = deploy.end();
            eprintln!("   the customers got: {codes}\n   deploy {}: {}", said.code, said.text);
            let stayed = machine.live().1 != good;
            if stayed {
                let (watch, verify) = (machine.ctl("watch"), machine.ctl("verify --local"));
                eprintln!("   watch {}: {}\n   verify {}: {}", watch.code, watch.text, verify.code, verify.text);
                machine.ctl("rollback --watch 5").good();
            }
            machine.whole();
            assert!(!stayed, "every customer was refused, and the release stayed");
        });
    }
    machine.round("the new server dies while it is watched", || {
        let release = machine.good_release();
        let deploy = machine.begin(&format!("blancectl deploy {release} --watch 45"));
        machine.until("the watch", 300, || machine.state()["run"]["step"] == "watch");
        let slot = machine.state()["run"]["to"].as_str().unwrap().to_owned();
        let customers = machine.customers(20, 5);
        machine.run(&format!("kill -9 $(docker inspect --format '{{{{.State.Pid}}}}' blance-core-{slot}-1)")).good();
        let said = deploy.end().bad("not live");
        let count = customers.stop();
        eprintln!("   {} good, {} failed\n{}", count["good"], count["bad"], said.text);
        machine.whole();
        assert_eq!(machine.live().1, good);
    });
    machine.round("the unit of the workflow is stopped in the middle", || {
        let customers = machine.customers(20, 5);
        for step in ["start", "watch"] {
            let release = machine.good_release();
            machine.run(&format!("systemctl start --no-block 'blance-deploy@{release}.service'")).good();
            machine.until(step, 120, || machine.state()["run"]["step"] == step);
            machine.run("systemctl stop 'blance-deploy@*'").good();
            machine.run("systemctl start blance-watch.service");
            machine.until("the watch ends it", 400, || {
                machine.run("systemctl start blance-watch.service");
                machine.state()["run"].is_null()
            });
            eprintln!("   {step}: live is {}, {}", machine.live().1, machine.state()["last"]["text"]);
            machine.whole();
        }
        no_loss(&customers.stop());
    });
    machine.end();
}

#[test]
fn a_deploy_killed_in_any_step_ends_whole() {
    let Some(machine) = crate::machine("killed", 3, Server::Stand) else { return };
    machine.first_deploy();
    machine.no_timers();
    for step in [
        "verify",
        "pull",
        "check",
        "backup",
        "free",
        "start",
        "smoke",
        "switch",
        "jobs",
        "watch",
        "clear",
        "back",
        "back_jobs",
    ] {
        machine.round(step, || {
            let change = match step {
                "clear" => bad("no-form"),
                "back" | "back_jobs" => bad("errors"),
                _ => Change::default(),
            };
            let release = machine.release(&change);
            // Without a fresh copy the step "backup" really makes one.
            machine.run("rm -rf /opt/blance/backup/*");
            let before = machine.live().1;
            let customers = machine.customers(20, 5);
            let caught = machine.killed_at(&format!("deploy {release} --watch 30"), step);
            let status = machine.ctl("status").text;
            let said = machine.ctl("up");
            eprintln!(
                "   caught: {caught}, up {:.1} s: {}",
                said.took.as_secs_f32(),
                said.text.replace('\n', "\n     ")
            );
            assert!(caught, "it never came to this step:\n{}", machine.run("cat /tmp/killed.log").text);
            assert!(step == "verify" || status.contains("interrupted"), "{status}");
            let count = customers.stop();
            machine.whole();
            let live = machine.live().1;
            assert!(live == before || live == release);
            assert!(
                !change.mood.is_empty() || matches!(step, "switch" | "jobs" | "watch") == (live == release),
                "{step}: {live}"
            );
            if change.mood != "errors" {
                no_loss(&count);
            }
            machine.ctl(&format!("deploy {} --watch 5", machine.good_release())).good();
            machine.whole();
        });
    }
    machine.round("the timer ends what was interrupted", || {
        machine.run("systemctl start blance-watch.timer").good();
        let customers = machine.customers(20, 5);
        for step in ["start", "switch", "watch"] {
            assert!(machine.killed_at(&format!("deploy {} --watch 30", machine.good_release()), step));
            machine.until(&format!("{step}: watch ends it"), 240, || machine.state()["run"].is_null());
            machine.whole();
        }
        no_loss(&customers.stop());
        let units =
            machine.run("systemctl --failed --no-legend; journalctl -u blance-watch --no-pager -o cat | tail -30").text;
        eprintln!("{units}");
        assert!(!units.contains("blance-watch.service loaded failed"), "{units}");
    });
    machine.end();
}

#[test]
fn only_a_signed_release_is_started_and_only_one_deploy_runs() {
    let Some(machine) = crate::machine("signed", 4, Server::Stand) else { return };
    let good = machine.first_deploy();
    machine.no_timers();
    let same = || {
        machine.whole();
        assert_eq!(machine.live().1, good);
    };
    machine.round("no signed file", || {
        let release = machine.unsigned(&Change::default());
        eprintln!("{}", machine.ctl(&format!("deploy {release} --watch 5")).bad("not live").text);
        same();
    });
    machine.round("signed with another key", || {
        let release = machine.unsigned(&Change::default());
        let other = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        machine.sign_with(&other, &release, 501);
        eprintln!("{}", machine.ctl(&format!("deploy {release} --watch 5")).bad("not live").text);
        same();
    });
    machine.round("a signed file that was changed", || {
        let release = machine.unsigned(&Change::default());
        machine.push_file(
            &format!("{{\"digest\":\"{release}\",\"sequence\":502,\"image\":\"x\",\"version\":\"1\"}}"),
            "untrusted comment: x\nnonsense",
            502,
        );
        eprintln!("{}", machine.ctl(&format!("deploy {release} --watch 5")).bad("not live").text);
        same();
    });
    machine.round("an older release that was never live", || {
        let release = machine.unsigned(&Change::default());
        machine.sign(&release, 1);
        eprintln!("{}", machine.ctl(&format!("deploy {release} --watch 5")).bad("older").text);
        same();
    });
    machine.round("a digest that nobody has", || {
        let said = machine.ctl(&format!("deploy sha256:{} --watch 5", "ab".repeat(32))).bad("not live");
        eprintln!("{}", said.text);
        same();
    });
    machine.round("two at once, five times", || {
        let customers = machine.customers(20, 5);
        for _ in 0..5 {
            let (one, two) = (machine.good_release(), machine.good_release());
            let script = |release: &str| format!("blancectl deploy {release} --watch 4");
            let (one, two) = (machine.begin(&script(&one)), machine.begin(&script(&two)));
            let mut codes = [one.end(), two.end()].map(|said| (said.code, said.text));
            codes.sort();
            assert_eq!((codes[0].0, codes[1].0), (0, 1), "{codes:#?}");
            assert!(codes[1].1.contains("Another blancectl is at work"), "{}", codes[1].1);
            machine.whole();
        }
        no_loss(&customers.stop());
    });
    machine.round("the timer of the watch does not turn a deploy away", || {
        // What happens once a minute, here all the time.
        machine
            .run("systemd-run --unit=looks bash -c 'while :; do blancectl watch > /dev/null 2>&1; sleep 0.2; done'")
            .good();
        let live = machine.live().1;
        let refused = (0..40)
            .filter(|_| {
                machine.run(&format!("blancectl deploy {live}")).text.contains("Another blancectl is at work: watch")
            })
            .count();
        machine.run("systemctl stop looks");
        assert_eq!(refused, 0, "of 40 deploys so many were turned away because the watch was looking");
    });
    machine.round("the registry is away", || {
        let release = machine.good_release();
        machine.run("docker stop registry").good();
        let said = machine.ctl(&format!("deploy {release} --watch 5")).bad("not live");
        eprintln!("{}", said.text);
        let said = machine.ctl("rollback --watch 5").good();
        eprintln!("   rollback without a registry: {:.1} s", said.took.as_secs_f32());
        machine.whole();
        machine.run("docker start registry").good();
    });
    machine.end();
}

#[test]
fn what_is_around_the_server_changes_only_when_asked() {
    let Some(machine) = crate::machine("around", 5, Server::Stand) else { return };
    machine.first_deploy();
    let web = "compose/edge/web.conf";
    let compose = "compose/compose.yml";
    machine.round("other rules for nginx need no permission and cost nothing", || {
        let change = Change {
            kit: &[(web, "server {", "server {\n  location = /live-new { return 204; }\n")],
            ..Change::default()
        };
        let release = machine.release(&change);
        let customers = machine.customers(60, 20);
        machine.ctl(&format!("deploy {release} --watch 5")).good();
        assert_eq!(machine.status_of(8080, "/live-new"), "204");
        machine.ctl("rollback --watch 5").good();
        assert_ne!(machine.status_of(8080, "/live-new"), "204");
        no_loss(&customers.stop());
        machine.whole();
    });
    machine.round("rules that nginx refuses", || {
        let change = Change { kit: &[(web, "server {", "server {\n  nonsense on;\n")], ..Change::default() };
        let release = machine.release(&change);
        let customers = machine.customers(20, 5);
        let said = machine.ctl(&format!("deploy {release} --watch 5")).bad("nginx does not accept");
        eprintln!("{}", said.text);
        no_loss(&customers.stop());
        machine.whole();
    });
    machine.round("another Compose file for nginx", || {
        let change = Change { kit: &[(compose, "\n  mem_limit: 512m", "\n  mem_limit: 500m")], ..Change::default() };
        let release = machine.release(&change);
        let customers = machine.customers(20, 5);
        machine.ctl(&format!("deploy {release} --watch 5")).bad("--infra");
        no_loss(&customers.stop());
        machine.whole();
        let customers = machine.customers(20, 5);
        let said = machine.ctl(&format!("deploy {release} --watch 5 --infra")).good();
        let count = customers.stop();
        eprintln!(
            "   --infra: {:.1} s; nobody was answered for {} ms, {} failed, {} streams cut",
            said.took.as_secs_f32(),
            count["silence_ms"],
            count["bad"],
            count["streams_cut"]
        );
        machine.whole();
        machine.ctl(&format!("deploy {} --watch 5 --infra", machine.good_release())).good();
        machine.whole();
    });
    machine.round("another nginx", || {
        let before = machine.run("grep NGINX_PIN /opt/blance/.env").text;
        machine.set("NGINX_PIN", &machine.pin(OTHER_NGINX));
        machine.ctl(&format!("deploy {} --watch 5", machine.good_release())).bad("--infra");
        machine.whole();
        machine.ctl("deploy --infra --watch 5").good();
        machine.whole();
        assert!(machine.run("docker inspect --format '{{.Config.Image}}' blance-edge-proxy-1").text.contains("1.31"));
        // A version that does not exist: the old one stays.
        machine.set("NGINX_PIN", &format!("9.9.9-alpine@sha256:{}", "cd".repeat(32)));
        eprintln!("{}", machine.ctl("deploy --infra --watch 5").bad("not live").text);
        machine.whole();
        machine.set("NGINX_PIN", before.split_once('=').unwrap().1);
        machine.ctl("deploy --infra --watch 5").good();
    });
    machine.round("settings of a refused deploy do not stay", || {
        let before = machine.run("cat /opt/blance/secrets/core.env").text;
        machine.set("BRANDNEW_MISTAKE", "1");
        machine.set("MAIL_FROM", "\"Shop <hello@shop.test>\"");
        machine.ctl(&format!("deploy {} --watch 5", machine.release(&bad("no-form")))).bad("not live");
        assert_eq!(machine.run("cat /opt/blance/secrets/core.env").text, before);
        machine.run("sed -i '/BRANDNEW_MISTAKE/d;/MAIL_FROM/d' /opt/blance/.env").good();
    });
    machine.round("maintenance", || {
        let customers = machine.customers(20, 5);
        machine.ctl("maintenance on").good();
        assert_eq!(
            (machine.status_of(80, "/v1/models"), machine.status_of(8080, "/login")),
            ("503".to_owned(), "503".to_owned())
        );
        assert!(machine.ctl("status").text.contains("MAINTENANCE IS ON"));
        // A deploy in between does not open the doors.
        machine.ctl(&format!("deploy {} --watch 5", machine.good_release())).good();
        assert_eq!(machine.status_of(8080, "/login"), "503");
        machine.ctl("maintenance off").good();
        assert_eq!(machine.status_of(8080, "/login"), "200");
        let count = customers.stop();
        let other: Vec<&String> =
            count["failures"].as_object().unwrap().keys().filter(|what| !what.contains("503")).collect();
        // A stream that was refused also counts as cut; one that had begun and broke off has another word.
        assert!(other.is_empty() && count["streams_whole"].as_u64() > Some(0), "{count:#}");
        machine.whole();
    });
    machine.end();
}
