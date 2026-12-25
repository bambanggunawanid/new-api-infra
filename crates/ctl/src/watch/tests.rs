use std::time::Duration;

use blance_common::Ms;

use super::{agent, once};
use crate::deploy::machine::{Kind, Order};
use crate::deploy::perform_tests::{after, at_rest, order};
use crate::layout::Slot;
use crate::release::tests::{digest, release};
use crate::sim::{Fuse, Sim};
use crate::time::{Time as _, day};

fn minute(sim: &Sim) {
    once(&sim.ctl()).unwrap();
    sim.clock.advance(Duration::from_mins(1));
}

/// Messages since the last call.
fn messages(sim: &Sim) -> Vec<String> {
    sim.telegram.borrow_mut().drain(..).collect()
}

#[test]
fn a_healthy_machine_is_quiet() {
    let sim = after(&[1]);
    messages(&sim);
    for _ in 0..5 {
        minute(&sim);
    }
    assert_eq!(messages(&sim), Vec::<String>::new());
    assert!(sim.say.text().ends_with("All is well."));
}

#[test]
fn a_server_that_hangs_is_told_once_and_started_again() {
    let sim = after(&[1]);
    messages(&sim);
    {
        let mut world = sim.world.borrow_mut();
        world.ready = false;
        world.containers.get_mut("core-blue").unwrap().health = "unhealthy".to_owned();
        // The world's own check is about deploys; here the server is ill by intention.
        world.served = false;
    }
    minute(&sim);
    minute(&sim);
    assert!(messages(&sim).is_empty(), "two bad checks may be a short trouble");
    minute(&sim);
    let told = messages(&sim);
    assert_eq!(told.len(), 1);
    assert!(told[0].contains("does not answer: 503 database locked. It hung and was started again."), "{told:?}");
    for _ in 0..30 {
        minute(&sim);
    }
    assert!(messages(&sim).is_empty());
    let restarts = sim.world.borrow().log.iter().filter(|l| l.starts_with("restart")).count();
    assert!((2..=3).contains(&restarts), "at most every 15 minutes: {restarts}");
    sim.world.borrow_mut().ready = true;
    minute(&sim);
    assert!(messages(&sim)[0].starts_with("Over:"));
}

#[test]
fn a_mistake_in_the_settings_silences_nothing() {
    let sim = after(&[1]);
    messages(&sim);
    let good = sim.read(".env");
    sim.write_settings(&format!("BROKEN LINE\n{good}"));
    assert!(once(&sim.ctl()).is_err(), "the unit shows it too");
    let told = messages(&sim);
    assert!(told[0].contains("The settings have a mistake") && told[0].contains("line 1"), "{told:?}");
    // The nightly copy goes on with the settings that worked.
    crate::backup::now(&sim.ctl()).unwrap();
    assert!(sim.say.text().contains("the settings of the last good deploy are used"));
    // Also when the token itself is the mistake.
    let broken = good.replace("TG_OPS_BOT_TOKEN='1:", "TG_OPS_BOT_TOKEN='x:");
    sim.write_settings(&broken);
    sim.clock.advance(Duration::from_hours(25));
    once(&sim.ctl()).unwrap_err();
    assert_eq!(messages(&sim).len(), 1);
}

#[test]
fn missing_rules_of_docker_are_told_with_their_repair() {
    let sim = after(&[1]);
    messages(&sim);
    sim.world.borrow_mut().firewall = "missing: Docker's own rules; sudo systemctl restart docker\n".to_owned();
    for _ in 0..3 {
        minute(&sim);
    }
    let told = messages(&sim).concat();
    assert!(told.contains("nginx does not reach the server and answers 404"), "{told}");
    assert!(told.contains("Next: sudo systemctl restart docker"), "{told}");
    let error = crate::machine::up(&sim.ctl()).unwrap_err();
    assert_eq!(error.next.unwrap(), "sudo systemctl restart docker");
}

#[test]
fn settings_that_others_can_read_are_closed() {
    use std::os::unix::fs::PermissionsExt as _;
    let sim = after(&[1]);
    minute(&sim);
    messages(&sim);
    std::fs::set_permissions(sim.path(".env"), std::fs::Permissions::from_mode(0o644)).unwrap();
    minute(&sim);
    assert!(messages(&sim)[0].contains(".env was open to other users"));
    let mode = std::fs::metadata(sim.path(".env")).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o400);
}

#[test]
fn many_new_starts_in_a_short_time_are_told() {
    let sim = after(&[1]);
    messages(&sim);
    for count in 0..5 {
        sim.world.borrow_mut().containers.get_mut("cloudflared").unwrap().restarts = count;
        minute(&sim);
    }
    let told = messages(&sim);
    assert_eq!(told.len(), 1);
    assert!(told[0].contains("cloudflared started again 3 times in 10 minutes"), "{told:?}");
}

#[test]
fn a_missing_backup_is_told_after_a_day_and_not_in_the_first_minute() {
    let sim = after(&[1]);
    messages(&sim);
    minute(&sim);
    assert!(messages(&sim).is_empty());
    sim.clock.advance(Duration::from_hours(27));
    minute(&sim);
    assert!(messages(&sim)[0].contains("There was no backup for"));
    crate::backup::now(&sim.ctl()).unwrap();
    minute(&sim);
    assert!(messages(&sim)[0].starts_with("Over:"));
}

#[test]
fn a_message_that_was_not_sent_is_tried_again_and_the_heartbeat_stays_away() {
    let sim = after(&[1]);
    sim.settings(&[("WATCH_HEARTBEAT_URL", "https://beat.test/x")]);
    let beats = |sim: &Sim| sim.http.asked.borrow().iter().filter(|a| a.url.contains("beat.test")).count();
    sim.http.on("beat.test", 200, "");
    minute(&sim);
    assert_eq!(beats(&sim), 1);
    sim.http.on("api.telegram.org", 500, "{}");
    sim.clock.advance(Duration::from_hours(27));
    minute(&sim);
    minute(&sim);
    assert_eq!(beats(&sim), 1, "the monitor outside must raise the alarm");
    let tries = sim.http.asked.borrow().iter().filter(|a| a.url.contains("telegram")).count();
    assert!(tries >= 3);
}

/// PAR-321
#[test]
fn old_access_logs_are_deleted() {
    let sim = after(&[1]);
    let now = sim.clock.now();
    let name = |days: u64| format!("access-{}.log", day(Ms::new(now.get()).minus(Duration::from_hours(24 * days))));
    for door in ["edge", "ops"] {
        for days in [0, 13, 14, 15, 60, 91] {
            std::fs::write(sim.path(&format!("logs/{door}/{}", name(days))), "x").unwrap();
        }
    }
    once(&sim.ctl()).unwrap();
    let left = |door: &str| std::fs::read_dir(sim.path(&format!("logs/{door}"))).unwrap().count();
    assert_eq!((left("edge"), left("ops")), (3, 5));
    assert!(sim.path(&format!("logs/edge/{}", name(14))).exists());
}

#[test]
fn an_interrupted_deploy_is_ended_by_the_next_round() {
    let sim = after(&[1]);
    let order = || crate::deploy::machine::Order {
        kind: crate::deploy::machine::Kind::Deploy,
        release: release(2),
        infra: false,
        accept_faults: false,
        watch_seconds: 60,
    };
    assert!(sim.with(Fuse::KillAt(40), |ctl| crate::deploy::drive::deploy(ctl, order())).is_none());
    minute(&sim);
    at_rest(&sim);
}

#[test]
fn a_server_that_never_finishes_is_ended_after_its_time() {
    let sim = after(&[1, 2]);
    sim.world.borrow_mut().slow_stop = u32::MAX;
    // `after` let it finish already: bring it back as one that hangs.
    let mut state = sim.ctl().state().unwrap();
    state.draining = Some(crate::state::Draining { slot: Slot::Blue, since: sim.clock.now(), told: None });
    sim.ctl().save(&state).unwrap();
    {
        let mut world = sim.world.borrow_mut();
        world.old_worker = None;
        let old = world.containers.get_mut("core-blue").unwrap();
        old.status = "running".to_owned();
        old.health = "stopping".to_owned();
    }
    minute(&sim);
    assert!(sim.ctl().state().unwrap().draining.is_some());
    sim.clock.advance(Duration::from_mins(17));
    minute(&sim);
    assert_eq!(sim.world.borrow().log.last().unwrap(), "stop blance-core-blue-1");
    assert!(sim.ctl().state().unwrap().draining.is_none());
}

#[test]
fn the_agent_takes_only_newer_releases_and_a_bad_one_only_once() {
    let sim = after(&[9]);
    agent(&sim.ctl(), 5).unwrap();
    assert!(sim.world.borrow().log.is_empty(), "nothing newer than release 9");

    let sim = after(&[3]);
    sim.world.borrow_mut().broken_start.insert(digest(9));
    agent(&sim.ctl(), 5).unwrap_err();
    sim.world.borrow_mut().log.clear();
    agent(&sim.ctl(), 5).unwrap();
    assert!(sim.world.borrow().log.is_empty(), "release 9 is not tried a second time");
    assert_eq!(at_rest(&sim), Slot::Blue);
    // What a person does in between does not make it a good one.
    let live = sim.ctl().state().unwrap().live_release().cloned().unwrap();
    let same = Order { kind: Kind::Same, release: live, ..order(3) };
    crate::deploy::drive::deploy(&sim.ctl(), same).unwrap();
    sim.world.borrow_mut().log.clear();
    agent(&sim.ctl(), 5).unwrap();
    assert!(sim.world.borrow().log.is_empty(), "release 9 is not tried again after deploy --same");

    let sim = after(&[3]);
    agent(&sim.ctl(), 5).unwrap();
    assert_eq!(sim.ctl().state().unwrap().live_release().unwrap().sequence, 9);
}

/// Three of forty customers got an error, and a scanner asked a thousand times for what is not there.
#[test]
fn an_alarm_names_the_numbers_that_it_judges_by() {
    use crate::accesslog::tests::{asked, line};
    use crate::deploy::perform_tests::write_log;
    for (status, wanted) in [(500, "3 of 40 requests"), (503, "3 of 4 requests")] {
        let sim = after(&[1]);
        sim.clock.advance(Duration::from_hours(1));
        messages(&sim);
        let at = |n: u64| sim.clock.now().minus(Duration::from_secs(n));
        let all = if status == 500 { 40 } else { 4 };
        let people = (0..all).map(|n| line(at(200 - n), if n < 3 { status } else { 200 }, "172.30.2.11"));
        let scan = (0..1000).map(|n| asked(at(150 - n / 10), "/old", 404, 0, "172.30.2.11"));
        write_log(&sim, &people.chain(scan).collect::<String>());
        minute(&sim);
        minute(&sim);
        let told = messages(&sim).concat();
        assert!(told.contains(wanted), "{told}");
    }
}
