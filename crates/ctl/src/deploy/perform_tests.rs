//! Whole deploys on the simulated machine.

use std::time::Duration;

use blance_common::Ms;

use super::drive::{deploy, rollback};
use super::machine::{Kind, Order, Step};
use crate::ctl::Ctl;
use crate::docker::Container;
use crate::layout::Slot;
use crate::lock::Lock;
use crate::machine::up;
use crate::release::Release;
use crate::release::tests::{digest, release};
use crate::sim::{Fuse, Sim};
use crate::time::Time as _;
use crate::trouble::Result;

pub fn order(number: u64) -> Order {
    let release = Release::asked(&digest(number)).unwrap();
    Order { kind: Kind::Deploy, release, infra: false, accept_faults: false, watch_seconds: 300 }
}

/// A machine with this many deploys behind it. Each leaves a database.
pub fn after(numbers: &[u64]) -> Sim {
    let sim = Sim::new();
    sim.publish(&(1..=9).map(release).collect::<Vec<_>>());
    for number in numbers {
        deploy(&sim.ctl(), order(*number)).unwrap();
        std::fs::write(sim.path("data/blance.db"), "the database").unwrap();
    }
    sim.world.borrow_mut().log.clear();
    sim
}

/// The machine is at rest, and its notes are true.
pub fn at_rest(sim: &Sim) -> Slot {
    let state = sim.ctl().state().unwrap();
    assert!(state.run.is_none() && state.restore.is_none(), "{state:?}");
    let live = state.live.expect("something is live");
    let world = sim.world.borrow();
    assert_eq!(world.nginx, Some(live));
    let server = &world.containers[live.service()];
    assert!(server.healthy());
    assert!(server.image.ends_with(&state.live_release().unwrap().digest), "{server:?}");
    assert!(!sim.path("compose/edge/live/maintenance").exists());
    assert!(!sim.path("secrets/core.env.before").exists());
    live
}

#[test]
fn the_first_deploy_starts_everything() {
    let sim = after(&[1]);
    assert_eq!(at_rest(&sim), Slot::Blue);
    let world = sim.world.borrow();
    for service in ["core-blue", "edge-proxy", "ops-proxy", "cloudflared", "bot"] {
        assert!(world.containers.get(service).is_some_and(Container::running), "{service}");
    }
    let upstream = sim.read("compose/edge/live/upstream.conf");
    assert!(upstream.starts_with("upstream core { server 172.30.2.11:8080"), "{upstream}");
    assert!(sim.read("compose/ops/live/upstream.conf").contains("172.30.3.11:9090"));
    let core = sim.read("secrets/core.env");
    assert!(core.contains("CORE_MASTER_KEYS") && !core.contains("tunnel-secret"));
    assert_eq!(sim.read("sbin-blancectl"), "blancectl of 0001");
    assert_eq!(sim.read("host/bootstrap.sh"), "kit/host/bootstrap.sh of 0001");
    assert_eq!(sim.telegram.borrow().len(), 1);
}

/// PAR-326: the files of the machine come with the release.
#[test]
fn a_second_deploy_moves_everything_and_lets_the_old_server_finish() {
    let sim = after(&[1, 2]);
    assert_eq!(at_rest(&sim), Slot::Green);
    assert_eq!(sim.world.borrow().active, Some(Slot::Green));
    assert_eq!(sim.read("compose/edge/nginx.conf"), "kit/compose/edge/nginx.conf of 0002");
    // The old one takes long to finish: the third deploy waits for it and does not cut it.
    sim.world.borrow_mut().slow_stop = 60;
    deploy(&sim.ctl(), order(3)).unwrap();
    assert_eq!(at_rest(&sim), Slot::Blue);
    let log = sim.world.borrow().log.clone();
    assert!(!log.iter().any(|l| l.starts_with("stop")), "{log:?}");
    assert!(sim.say.text().contains("still finishes its last answers"));
    // A copy was made before each deploy but the first.
    let copies = crate::backup::here(&sim.ctl()).unwrap();
    assert!(!copies.is_empty() && !sim.path("data/snapshot").exists());
}

/// An answer that takes longer than the watch leaves an old worker behind, and its connection may bring one more request.
#[test]
fn the_old_server_stays_as_long_as_nginx_can_send_it_somebody() {
    let sim = after(&[1]);
    sim.world.borrow_mut().worker_life = 1000;
    deploy(&sim.ctl(), order(2)).unwrap();
    let told = || sim.world.borrow().log.iter().any(|l| l.starts_with("term") || l.starts_with("stop"));
    let waiting = || sim.ctl().state().unwrap().draining.is_some_and(|d| d.told.is_none());
    assert!(!told() && waiting());
    for _ in 0..5 {
        crate::watch::once(&sim.ctl()).unwrap();
        sim.clock.advance(Duration::from_mins(1));
    }
    assert!(!told() && waiting());
    sim.world.borrow_mut().old_worker = None;
    crate::watch::once(&sim.ctl()).unwrap();
    assert!(told() && !waiting());
    assert_eq!(at_rest(&sim), Slot::Green);

    // A worker that is always there, for whatever reason, does not hold the old server for ever.
    let sim = after(&[1]);
    sim.world.borrow_mut().worker_life = 1000;
    deploy(&sim.ctl(), order(2)).unwrap();
    sim.world.borrow_mut().old_worker = Some((Slot::Green, 1000));
    sim.clock.advance(Duration::from_mins(18));
    crate::watch::once(&sim.ctl()).unwrap();
    assert!(sim.world.borrow().log.contains(&"term blance-core-blue-1".to_owned()));
}

#[test]
fn a_server_that_does_not_start_changes_nothing() {
    let sim = after(&[1]);
    sim.world.borrow_mut().broken_start.insert(digest(2));
    let before = sim.read("secrets/core.env");
    sim.settings(&[("SMTP_PORT", "2525")]);
    let error = deploy(&sim.ctl(), order(2)).unwrap_err();
    assert!(error.what.contains("not live"));
    assert!(sim.say.text().contains("panicked at start"), "the server's own words are shown");
    assert_eq!(at_rest(&sim), Slot::Blue);
    assert!(!sim.world.borrow().containers.contains_key("core-green"));
    assert_eq!(sim.read("secrets/core.env"), before);
    assert!(sim.telegram.borrow().last().unwrap().contains("did not succeed"));
}

#[test]
fn a_server_with_a_broken_page_never_gets_a_customer() {
    let sim = after(&[1]);
    sim.world.borrow_mut().broken_pages.insert(digest(2));
    deploy(&sim.ctl(), order(2)).unwrap_err();
    assert_eq!(at_rest(&sim), Slot::Blue);
    assert_eq!(sim.world.borrow().log, ["up core-green"]);
}

/// The log of the new server fills as soon as it is there, one line a second.
fn log(sim: &Sim, status: impl Fn(u64) -> u16) {
    let line =
        |n| crate::accesslog::tests::line(sim.clock.now().plus(Duration::from_secs(n)), status(n), "172.30.2.12");
    write_log(sim, &(0..60).map(line).collect::<String>());
}

pub fn write_log(sim: &Sim, lines: &str) {
    let log = sim.path("logs/edge/access-2026-12-23.log");
    std::fs::write(&log, lines).unwrap();
    // The simulated clock runs ahead of the disk.
    let at = std::time::UNIX_EPOCH + Duration::from_millis(u64::try_from(sim.clock.now().get()).unwrap() + 60_000);
    std::fs::File::options().write(true).open(&log).unwrap().set_modified(at).unwrap();
}

/// PAR-326, PAR-328, PAR-333: the files go back together with the program.
#[test]
fn errors_after_the_switch_bring_the_old_server_back() {
    let sim = after(&[1]);
    log(&sim, |n| if n % 3 == 0 { 502 } else { 200 });
    deploy(&sim.ctl(), order(2)).unwrap_err();
    assert_eq!(at_rest(&sim), Slot::Blue);
    assert!(sim.say.text().contains("requests ended in an error"), "{}", sim.say.text());
    // The bad one stays until nginx has let go of it, then the next round of `watch` ends it.
    let told = || sim.world.borrow().log.contains(&"term blance-core-green-1".to_owned());
    assert!(!told());
    for _ in 0..3 {
        crate::watch::once(&sim.ctl()).unwrap();
    }
    assert!(told());
    assert_eq!(sim.read("compose/edge/nginx.conf"), "kit/compose/edge/nginx.conf of 0001");
}

/// A slot is used by every second release. What a bad one did in it says nothing about the good one that came after.
#[test]
fn errors_of_an_earlier_release_in_the_same_slot_excuse_nobody() {
    let line = crate::accesslog::tests::line;
    // The server before is release 3, in the slot blue. Its place failed everybody eight minutes ago, or half a minute ago.
    for (ago, stays) in [(8 * 60, false), (30, true)] {
        let sim = after(&[1, 2, 3]);
        let now = sim.clock.now();
        let begun = sim.ctl().state().unwrap().since.blue.unwrap();
        assert_eq!(now.minus(Duration::from_secs(ago)) > begun, stays, "the times of this test are wrong");
        let earlier = (0..25).map(|n| line(now.minus(Duration::from_secs(ago - n)), 500, "172.30.2.11"));
        let good = (0..4).map(|n| line(now.minus(Duration::from_secs(4 - n)), 200, "172.30.2.11"));
        let new = (0..60).map(|n| line(now.plus(Duration::from_secs(n)), 500, "172.30.2.12"));
        write_log(&sim, &earlier.chain(good).chain(new).collect::<String>());
        let done = deploy(&sim.ctl(), order(4));
        assert_eq!(done.is_ok(), stays, "{ago} s ago: {}", sim.say.text());
        assert_eq!(at_rest(&sim), if stays { Slot::Green } else { Slot::Blue });
    }
}

/// At night nobody comes whose errors could be counted, so the server is asked again.
#[test]
fn a_server_that_breaks_after_the_switch_goes_back_without_a_customer() {
    let sim = after(&[1]);
    sim.world.borrow_mut().broken_later.insert(digest(2));
    deploy(&sim.ctl(), order(2)).unwrap_err();
    assert_eq!(at_rest(&sim), Slot::Blue);
    assert!(sim.say.text().contains("The sign-in page answered 500"), "{}", sim.say.text());

    // The real answer is asked for once more at the end, and compared with the old server.
    let sim = after(&[1]);
    sim.settings(&[("VERIFY_API_KEY", "k"), ("VERIFY_MODEL", "m")]);
    deploy(&sim.ctl(), order(2)).unwrap();
    sim.world.borrow_mut().broken_answers.extend([digest(2), digest(3)]);
    deploy(&sim.ctl(), order(3)).unwrap();
    assert!(sim.say.text().contains("The old server has the same trouble"));
}

/// A new machine after a loss, as the runbook builds it: the settings come from the password manager with the test key in them, and the database that
/// knows this key comes only with the restore, which needs a server.
#[test]
fn a_new_machine_starts_although_its_empty_database_does_not_know_the_test_key() {
    let sim = Sim::new();
    sim.publish(&(1..=9).map(release).collect::<Vec<_>>());
    sim.settings(&[("VERIFY_API_KEY", "k"), ("VERIFY_MODEL", "m")]);
    sim.world.borrow_mut().no_test_key = true;
    deploy(&sim.ctl(), order(1)).unwrap();
    at_rest(&sim);
    assert!(sim.say.text().contains("does not know VERIFY_API_KEY"), "{}", sim.say.text());
    // Any other trouble still stops the first server.
    let sim = Sim::new();
    sim.publish(&(1..=9).map(release).collect::<Vec<_>>());
    sim.settings(&[("VERIFY_API_KEY", "k"), ("VERIFY_MODEL", "m")]);
    sim.world.borrow_mut().broken_answers.insert(digest(1));
    deploy(&sim.ctl(), order(1)).unwrap_err();
}

#[test]
fn a_release_that_turns_everybody_away_goes_back() {
    let sim = after(&[1]);
    sim.clock.advance(Duration::from_hours(1));
    // Everybody comes once a minute, before and after the switch.
    let line = |n: i64| {
        let at = Ms::new(sim.clock.now().get() + n * 1000);
        let (status, address) = if n < 0 { (200, "172.30.2.11") } else { (503, "172.30.2.12") };
        crate::accesslog::tests::asked(at, "/v1/messages", status, 1, address)
            .replace("203.0.113.9", &format!("203.0.113.{}", n.rem_euclid(60)))
    };
    write_log(&sim, &(-120..120).map(line).collect::<String>());
    deploy(&sim.ctl(), order(2)).unwrap_err();
    assert_eq!(at_rest(&sim), Slot::Blue);
    assert!(sim.say.text().contains("customers of /v1/messages are turned away"), "{}", sim.say.text());
}

/// The way back must not need the setting that is wrong.
#[test]
fn a_wrong_token_of_the_tunnel_does_not_stay() {
    let sim = after(&[1]);
    sim.world.borrow_mut().token = Some(crate::settings::tests::TUNNEL.to_owned());
    // {"a":"1","t":"2","s":"another-secret"}
    sim.settings(&[("TUNNEL_TOKEN", "eyJhIjoiMSIsInQiOiIyIiwicyI6ImFub3RoZXItc2VjcmV0In0=")]);
    let error = deploy(&sim.ctl(), Order { infra: true, ..order(2) }).unwrap_err();
    assert!(error.next.unwrap().contains("blancectl logs cloudflared"));
    assert_eq!(at_rest(&sim), Slot::Blue);
    assert!(sim.world.borrow().containers["cloudflared"].healthy());
    let error = crate::machine::restart(&sim.ctl(), "cloudflared", false).unwrap_err();
    assert!(error.what.contains("It runs with those of before."), "{error}");
    assert!(sim.world.borrow().containers["cloudflared"].healthy());
}

#[test]
fn an_older_release_is_refused_with_its_reason() {
    let sim = after(&[5]);
    deploy(&sim.ctl(), order(4)).unwrap_err();
    let text = sim.say.text();
    let end = text.split("Deploying").last().unwrap();
    assert!(end.contains("Release 4 is older than release 5") && !end.contains("done in"), "{end}");
}

#[test]
fn an_operator_can_turn_a_running_deploy_round() {
    let sim = after(&[1]);
    // An old request from before this deploy is thrown away at its start.
    std::fs::write(sim.path("go-back"), "").unwrap();
    deploy(&sim.ctl(), order(2)).unwrap();
    assert_eq!(at_rest(&sim), Slot::Green);

    // Stopped in the middle of watching, as when a second terminal asks while the first one waits.
    let sim = after(&[1]);
    let mut n = 1;
    while !sim.ctl().state().unwrap().run.is_some_and(|run| run.step == Step::Watch) {
        if sim.with(Fuse::KillAt(n), |ctl| up(ctl).and_then(|()| deploy(ctl, order(2)))).is_some() {
            panic!("it was never seen watching");
        }
        n += 1;
    }
    std::fs::write(sim.path("go-back"), "").unwrap();
    up(&sim.ctl()).unwrap();
    assert_eq!(at_rest(&sim), Slot::Blue);
    assert!(sim.say.text().contains("An operator asked to go back"));
}

/// PAR-328, PAR-337
#[test]
fn going_back_works_while_the_registry_is_down() {
    let sim = after(&[1, 2]);
    sim.http.rule(|ask| ask.url.contains("ghcr.io").then(|| Err(crate::trouble::Trouble::new("down"))));
    rollback(&sim.ctl(), None, 5).unwrap();
    assert_eq!(at_rest(&sim), Slot::Blue);
    assert_eq!(sim.ctl().state().unwrap().live_release().unwrap().sequence, 1);
    // And forward again, by its digest.
    rollback(&sim.ctl(), Some(&digest(2)), 5).unwrap();
    assert_eq!(sim.ctl().state().unwrap().live_release().unwrap().sequence, 2);
    let error = rollback(&sim.ctl(), Some(&digest(7)), 5).unwrap_err();
    assert!(error.what.contains("was not live here"));
}

/// PAR-327
#[test]
fn a_new_nginx_needs_permission() {
    let sim = after(&[1]);
    let pin = format!("1.31.0-alpine@{}", digest(77));
    sim.settings(&[("NGINX_PIN", &pin)]);
    deploy(&sim.ctl(), order(2)).unwrap_err();
    assert!(sim.say.text().contains("--infra"), "{}", sim.say.text());
    assert_eq!(at_rest(&sim), Slot::Blue);
    deploy(&sim.ctl(), Order { infra: true, ..order(2) }).unwrap();
    assert_eq!(at_rest(&sim), Slot::Green);
    assert!(sim.world.borrow().containers["edge-proxy"].image.contains(&digest(77)));
}

#[test]
fn two_at_once_are_refused() {
    let sim = after(&[1]);
    let ctl = sim.ctl();
    let _busy = Lock::take(&ctl, "deploy release 5").unwrap();
    let error = deploy(&ctl, order(2)).unwrap_err();
    assert!(error.what.starts_with("Another blancectl is at work: deploy release 5, since"), "{error}");
}

#[test]
fn a_foreign_release_and_wrong_settings_stop_before_anything() {
    let sim = after(&[1]);
    sim.settings(&[("SMTP_HSOT", "x")]);
    deploy(&sim.ctl(), order(2)).unwrap_err();
    assert!(sim.say.text().contains("Did you mean SMTP_HOST"));
    sim.settings(&[("RELEASE_PUBLIC_KEY", &crate::release::tests::Signer::new().public())]);
    deploy(&sim.ctl(), order(2)).unwrap_err();
    assert!(sim.say.text().contains("not signed with the key in RELEASE_PUBLIC_KEY"));
    assert_eq!(at_rest(&sim), Slot::Blue);
    assert!(sim.world.borrow().log.is_empty());
}

/// Runs a deploy again and again, with the fuse one operation later each time.
fn at_every_operation(fuse: fn(u64) -> Fuse, check: impl Fn(&Sim, u64, Option<Result<()>>)) {
    let mut n = 1;
    loop {
        let sim = after(&[1]);
        let result = sim.with(fuse(n), |ctl: &Ctl| deploy(ctl, order(2)));
        if sim.count.get() < n {
            assert!(n > 60, "a deploy has more than {n} operations");
            return;
        }
        check(&sim, n, result);
        n += 1;
    }
}

#[test]
fn killed_at_any_moment_the_next_command_puts_it_in_order() {
    at_every_operation(Fuse::KillAt, |sim, n, result| {
        assert!(result.is_none(), "operation {n}");
        // At this point customers are served, though nobody has cleaned up; `Sim` checks it after each operation.
        up(&sim.ctl()).unwrap_or_else(|error| panic!("operation {n}: {error}"));
        at_rest(sim);
        // And the way is free for the next one.
        deploy(&sim.ctl(), order(3)).unwrap_or_else(|error| panic!("operation {n}: {error}"));
        at_rest(sim);
    });
}

#[test]
fn whatever_fails_once_customers_keep_their_server() {
    at_every_operation(Fuse::FailAt, |sim, n, _| {
        up(&sim.ctl()).unwrap_or_else(|error| panic!("operation {n}: {error}"));
        at_rest(sim);
        deploy(&sim.ctl(), order(3)).unwrap_or_else(|error| panic!("operation {n}: {error}"));
        at_rest(sim);
    });
}
