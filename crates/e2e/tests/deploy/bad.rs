//! E41: releases that are no good, the program of before on a newer schema, and a deploy during a drain.

use crate::machine::{Change, no_loss};
use crate::town::{Town, ask};

#[test]
fn e41_a_bad_release_goes_back_and_an_older_program_works_on_a_newer_schema() {
    let Some(_runtime) = crate::ready() else { return };
    let town = Town::new("e41", 21);
    let machine = &town.machine;
    machine.first_deploy();
    town.open_the_street();
    machine.no_timers();
    let client = town.client();
    let served = || {
        machine.whole_real();
        town.wait(ask(&client, &town.budi.key)).unwrap();
    };
    served();
    for mood in ["exit", "hang", "errors"] {
        machine.round(mood, || {
            let good = machine.live();
            let release = machine.release(&Change { mood, ..Change::default() });
            let customers = machine.customers_with(20, 10, 20);
            // As long as on the real machine: whoever comes back sooner has not waited for the end.
            let said = machine.ctl(&format!("deploy {release} --watch 300")).bad("not live");
            let count = customers.stop();
            eprintln!(
                "   {:.1} s, {} good, {} failed\n{}",
                said.took.as_secs_f32(),
                count["good"],
                count["bad"],
                said.text
            );
            assert_eq!(machine.live(), good);
            served();
            if mood == "errors" {
                // It answered everything about itself well, so some customers met it. Not for long.
                assert!(count["bad"].as_u64() > Some(0), "nobody met the bad release: {count:#}");
                assert!(said.text.contains("requests ended in an error of the new server"), "{}", said.text);
                assert!(said.took.as_secs() < 240, "it stayed until the end of the watch");
            } else {
                no_loss(&count);
            }
        });
    }
    machine.round("the program of before on a newer schema", || {
        let before = machine.live().1;
        let steps = || town.one("SELECT group_concat(version) FROM schema_info");
        assert_eq!(steps(), "1");
        let release = machine.release(&Change { mood: "next", ..Change::default() });
        let customers = machine.customers_with(20, 10, 20);
        machine.ctl(&format!("deploy {release} --watch 10")).good();
        // Until its answers end, the server of before works on the new schema beside the new one.
        assert_eq!(steps(), "1,2");
        served();
        machine.ctl("rollback --watch 10").good();
        assert_eq!((machine.live().1, steps()), (before, "1,2".to_owned()));
        served();
        // People do more than ask a model.
        town.wait(async {
            let mut budi = town.visitor("198.51.100.41");
            budi.sign_in(&town.budi.person).await;
            for page in ["/app", "/app/requests", "/app/money", "/app/account"] {
                assert_eq!(budi.get(page).await.status, 200, "{page}");
            }
            let pause = format!("/app/keys/{}/pause", town.budi.spare.1);
            budi.get(&pause).await;
            let paused = budi.send(&pause, &[]).await;
            assert!(paused.status < 400, "{paused:?}");
        });
        assert_eq!(town.one("SELECT count(*) FROM api_keys WHERE state = 'paused'"), "1");
        machine.ctl("backup").good();
        no_loss(&customers.stop());
        assert_eq!(machine.ctl("server doctor").code, 0);
    });
    machine.round("a database that is too new for the program of before", || {
        let live = machine.live();
        let base = "sqlite3 -cmd '.timeout 30000' /opt/blance/data/blance.db";
        machine.run(&format!("{base} \"INSERT INTO schema_info VALUES (3, '9.0.0', 1)\"")).good();
        let customers = machine.customers_with(20, 5, 10);
        let said = machine.ctl("rollback --watch 5");
        eprintln!("{}", said.text);
        let count = customers.stop();
        machine.run(&format!("{base} \"DELETE FROM schema_info WHERE version = 3\"")).good();
        assert_eq!(said.code, 1, "{}", said.text);
        assert!(said.text.contains("9.0.0"), "nobody was told why: {}", said.text);
        assert_eq!(machine.live(), live);
        no_loss(&count);
        served();
    });
    machine.round("a second deploy while the first one still drains", || {
        let customers = machine.customers_with(20, 20, 40);
        machine.ctl(&format!("deploy {} --watch 5", machine.good_release())).good();
        let last = machine.good_release();
        let said = machine.ctl(&format!("deploy {last} --watch 5")).good();
        eprintln!("   the second one took {:.1} s\n{}", said.took.as_secs_f32(), said.text);
        assert!(said.text.contains("still finishes its last answers"), "nothing was left to wait for: {}", said.text);
        assert_eq!(machine.live().1, last);
        served();
        no_loss(&customers.stop());
    });
    machine.no_faults();
}
