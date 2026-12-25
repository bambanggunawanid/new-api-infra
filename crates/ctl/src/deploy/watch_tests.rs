//! What the watch after the switch sees, and what it must not be fooled by.

use std::cell::RefCell;
use std::time::Duration;

use blance_common::{Ms, TestClock};

use super::drive::{deploy, rollback};
use super::machine::{Order, Step};
use super::perform_tests::{after, at_rest, order, write_log};
use crate::accesslog::tests::{asked, line};
use crate::layout::Slot;
use crate::lock::Lock;
use crate::machine::up;
use crate::release::tests::digest;
use crate::sim::{Fuse, Sim};
use crate::time::Time;

const BLUE: &str = "172.30.2.11";
const GREEN: &str = "172.30.2.12";

/// Lines of a server, one a second, the first one `from` seconds from now.
fn lines(sim: &Sim, from: i64, count: i64, address: &str, status: impl Fn(i64) -> u16) -> String {
    (0..count).map(|n| line(at(sim, from + n), status(n), address)).collect()
}

fn at(sim: &Sim, seconds: i64) -> Ms {
    Ms::new(sim.clock.now().get() + seconds * 1000)
}

/// Release 2 comes after release 1, with this log. Says who is live then.
fn with_log(log: impl Fn(&Sim) -> String) -> (Slot, String) {
    let sim = after(&[1]);
    // Release 1 has had its customers for a while.
    sim.clock.advance(Duration::from_hours(1));
    write_log(&sim, &log(&sim));
    let _ = deploy(&sim.ctl(), order(2));
    (at_rest(&sim), sim.say.text())
}

/// The deploy of release 2 is killed as soon as it comes to this step.
fn killed_at(step: Step, prepare: impl Fn(&Sim), order: &Order) -> Sim {
    for n in 1..300 {
        let sim = after(&[1]);
        sim.clock.advance(Duration::from_hours(1));
        prepare(&sim);
        assert!(sim.with(Fuse::KillAt(n), |ctl| deploy(ctl, order.clone())).is_none(), "it never came to {step:?}");
        if sim.ctl().state().unwrap().run.is_some_and(|run| run.step == step) {
            return sim;
        }
    }
    panic!("it never came to {step:?}");
}

/// At night one request failed, of the only one that came. That is no excuse for a server that fails everybody.
#[test]
fn a_single_error_of_the_old_server_excuses_nobody() {
    let (live, said) = with_log(|sim| lines(sim, -60, 1, BLUE, |_| 500) + &lines(sim, 0, 60, GREEN, |_| 500));
    assert_eq!(live, Slot::Blue, "{said}");
    let (live, said) = with_log(|sim| lines(sim, -60, 1, BLUE, |_| 503) + &lines(sim, 0, 60, GREEN, |_| 503));
    assert_eq!(live, Slot::Blue, "{said}");
}

/// Two of five failed before, and now all of them do.
#[test]
fn a_poor_server_is_not_replaced_by_one_that_fails_everybody() {
    let (live, said) = with_log(|sim| {
        lines(sim, -300, 100, BLUE, |n| if n % 5 < 2 { 500 } else { 200 }) + &lines(sim, 0, 60, GREEN, |_| 500)
    });
    assert_eq!(live, Slot::Blue, "{said}");
}

#[test]
fn a_repair_that_is_not_perfect_stays() {
    let (live, said) = with_log(|sim| {
        lines(sim, -300, 100, BLUE, |_| 500) + &lines(sim, 0, 60, GREEN, |n| if n % 4 == 0 { 500 } else { 200 })
    });
    assert_eq!(live, Slot::Green, "{said}");
    // Whoever makes the models is down, for both.
    let (live, said) = with_log(|sim| lines(sim, -300, 100, BLUE, |_| 503) + &lines(sim, 0, 60, GREEN, |_| 503));
    assert_eq!(live, Slot::Green, "{said}");
}

/// A good server has one error in two hundred. It must not depend on when that one comes.
#[test]
fn a_single_error_does_not_send_a_good_release_back() {
    let (live, said) = with_log(|sim| {
        let before: String =
            (0..1000).map(|n| line(at(sim, -500 + n / 2), if n % 200 == 0 { 500 } else { 200 }, BLUE)).collect();
        before + &lines(sim, 0, 200, GREEN, |n| if n == 20 { 500 } else { 200 })
    });
    assert_eq!(live, Slot::Green, "{said}");
}

/// Between the switch and the watch the background jobs and the bot move, which can take a minute.
#[test]
fn who_came_before_the_watch_began_counts_too() {
    let sim = killed_at(Step::Jobs, |_| {}, &order(2));
    write_log(&sim, &lines(&sim, 1, 5, GREEN, |_| 500));
    sim.clock.advance(Duration::from_mins(1));
    up(&sim.ctl()).unwrap();
    assert_eq!(at_rest(&sim), Slot::Blue, "{}", sim.say.text());
}

/// `state.json` of an older blancectl does not say since when the slots have their releases.
#[test]
fn old_notes_do_not_bring_the_old_excuse_back() {
    let sim = after(&[1, 2, 3]);
    let mut state: serde_json::Value = serde_json::from_str(&sim.read("state.json")).unwrap();
    state.as_object_mut().unwrap().remove("since").unwrap();
    std::fs::write(sim.path("state.json"), state.to_string()).unwrap();
    let log =
        lines(&sim, -480, 25, BLUE, |_| 500) + &lines(&sim, -4, 4, BLUE, |_| 200) + &lines(&sim, 0, 60, GREEN, |_| 500);
    write_log(&sim, &log);
    let _ = deploy(&sim.ctl(), order(4));
    assert_eq!(at_rest(&sim), Slot::Blue, "{}", sim.say.text());
}

/// One of the two formats fails. Those who use it are few.
#[test]
fn a_release_that_breaks_one_format_goes_back() {
    let traffic = |sim: &Sim, from: i64, address: &str, chat: u16| -> String {
        (0..600)
            .map(|n| {
                let (path, status) = if n % 100 == 0 { ("/v1/chat/completions", chat) } else { ("/v1/messages", 200) };
                asked(at(sim, from + n / 2), path, status, 1, address)
            })
            .collect()
    };
    let (live, said) = with_log(|sim| traffic(sim, -300, BLUE, 200) + &traffic(sim, 0, GREEN, 500));
    assert_eq!(live, Slot::Blue, "{said}");
    assert!(said.contains("/v1/chat"), "{said}");
    let (live, said) = with_log(|sim| traffic(sim, -300, BLUE, 500) + &traffic(sim, 0, GREEN, 500));
    assert_eq!(live, Slot::Green, "it was broken before: {said}");
}

/// Nobody gets an answer, and after a while they go. There is no status to count.
#[test]
fn a_release_that_lets_everybody_wait_goes_back() {
    let of = |sim: &Sim, from: i64, address: &str, status: u16, seconds: u32| -> String {
        (0..40).map(|n| asked(at(sim, from + n), "/v1/messages", status, seconds, address)).collect()
    };
    let (live, said) = with_log(|sim| of(sim, -300, BLUE, 200, 40) + &of(sim, 0, GREEN, 499, 60));
    assert_eq!(live, Slot::Blue, "{said}");
    // Somebody who stops an answer after a second has changed their mind.
    let (live, said) = with_log(|sim| of(sim, -300, BLUE, 200, 40) + &of(sim, 0, GREEN, 499, 1));
    assert_eq!(live, Slot::Green, "{said}");
}

/// No key is right any more. That is no error in the eyes of the server.
#[test]
fn a_release_that_refuses_everybody_goes_back() {
    let (live, said) = with_log(|sim| lines(sim, -300, 100, BLUE, |_| 200) + &lines(sim, 0, 100, GREEN, |_| 401));
    assert_eq!(live, Slot::Blue, "{said}");
    // One program with a wrong key among others is not the fault of a release.
    let (live, said) = with_log(|sim| {
        lines(sim, -300, 100, BLUE, |_| 200) + &lines(sim, 0, 100, GREEN, |n| if n % 5 == 0 { 200 } else { 401 })
    });
    assert_eq!(live, Slot::Green, "{said}");
}

/// Thousands of requests a second: the lines from before the switch are soon out of reach.
#[test]
fn how_the_old_server_did_is_not_forgotten() {
    let short = Order { watch_seconds: 10, ..order(2) };
    let half = |n: i64| if n % 2 == 0 { 500 } else { 200 };
    let sim = killed_at(Step::Watch, |sim| write_log(sim, &lines(sim, -300, 200, BLUE, half)), &short);
    let pad = "x".repeat(4000);
    let mut log = sim.read("logs/edge/access-2026-12-23.log");
    for n in 0..4300 {
        log.push_str(&line(at(&sim, 1), half(n), GREEN).replace('}', &format!(",\"ua\":\"{pad}\"}}")));
    }
    write_log(&sim, &log);
    up(&sim.ctl()).unwrap();
    assert_eq!(at_rest(&sim), Slot::Green, "{}", sim.say.text());
}

/// The server at the other end has a bad second just when the watch ends.
#[test]
fn one_failed_answer_does_not_send_a_good_release_back() {
    let sim = after(&[1]);
    sim.settings(&[("VERIFY_API_KEY", "k"), ("VERIFY_MODEL", "m")]);
    sim.world.borrow_mut().flaky = 1;
    let _ = deploy(&sim.ctl(), order(2));
    assert_eq!(at_rest(&sim), Slot::Green, "{}", sim.say.text());
}

/// Somebody edits `.env` for the next deploy while this one is watched.
#[test]
fn a_typing_error_in_the_settings_does_not_send_a_good_release_back() {
    let sim = killed_at(Step::Watch, |_| {}, &order(2));
    sim.settings(&[("SMTP_HSOT", "x")]);
    let _ = up(&sim.ctl());
    assert_eq!(at_rest(&sim), Slot::Green, "{}", sim.say.text());
}

/// An operator stops all model requests because something is wrong, and deploys the repair.
#[test]
fn a_repair_stays_while_everything_is_stopped_on_purpose() {
    for stopped in [true, false] {
        let sim = after(&[1]);
        sim.clock.advance(Duration::from_hours(1));
        sim.world.borrow_mut().stopped = stopped;
        write_log(&sim, &(lines(&sim, -300, 100, BLUE, |_| 200) + &lines(&sim, 0, 60, GREEN, |_| 503)));
        let _ = deploy(&sim.ctl(), order(2));
        assert_eq!(at_rest(&sim), if stopped { Slot::Green } else { Slot::Blue }, "{}", sim.say.text());
    }
}

/// The deploy ends well in the second in which somebody asks it to turn round.
#[test]
fn a_rollback_that_comes_a_second_late_still_goes_back() {
    let sim = killed_at(Step::Watch, |_| {}, &order(2));
    let mut ctl = sim.ctl();
    let lock = Lock::take(&ctl, "deploy release 2").unwrap();
    let other = sim.clone();
    let ends = move || {
        drop(lock);
        std::fs::remove_file(other.path("go-back")).unwrap();
        up(&other.ctl()).unwrap();
        assert_eq!(at_rest(&other), Slot::Green);
    };
    ctl.time = Box::new(Meanwhile { clock: sim.clock.clone(), then: RefCell::new(Some(Box::new(ends))) });
    rollback(&ctl, None, 5).unwrap();
    assert_eq!(at_rest(&sim), Slot::Blue, "{}", sim.say.text());
}

/// The timer ends the interrupted deploy, and customers are back before the operator's command gets its turn. It must not go
/// one release further.
#[test]
fn a_rollback_that_waited_goes_back_only_once() {
    let bad = |sim: &Sim| write_log(sim, &lines(sim, 0, 60, GREEN, |_| 500));
    let sim = killed_at(Step::Back, bad, &order(2));
    let mut ctl = sim.ctl();
    // An earlier release is known here, and nobody means that one.
    let mut state = ctl.state().unwrap();
    state.releases.push(crate::release::tests::release(9));
    ctl.save(&state).unwrap();
    let lock = Lock::for_watch(&ctl).unwrap().unwrap();
    let other = sim.clone();
    let ends = move || {
        drop(lock);
        up(&other.ctl()).unwrap();
    };
    ctl.time = Box::new(Meanwhile { clock: sim.clock.clone(), then: RefCell::new(Some(Box::new(ends))) });
    rollback(&ctl, None, 5).unwrap();
    assert_eq!(at_rest(&sim), Slot::Blue, "{}", sim.say.text());
    assert!(!sim.say.text().contains("Going back to"), "{}", sim.say.text());
}

/// Wherever the program ends, or whatever fails once, on the way there or back: a release that fails everybody is gone in
/// the end. Nobody may be at the machine for a while.
#[test]
fn a_bad_release_does_not_stay_wherever_it_is_interrupted() {
    for fuse in [Fuse::KillAt, Fuse::FailAt] {
        let mut n = 1;
        loop {
            let sim = after(&[1]);
            sim.clock.advance(Duration::from_hours(1));
            write_log(&sim, &(lines(&sim, -300, 100, BLUE, |_| 200) + &lines(&sim, 0, 60, GREEN, |_| 500)));
            let _ = sim.with(fuse(n), |ctl| deploy(ctl, order(2)));
            if sim.count.get() < n {
                break;
            }
            sim.clock.advance(Duration::from_mins(7));
            up(&sim.ctl()).unwrap_or_else(|error| panic!("operation {n}: {error}"));
            assert_eq!(at_rest(&sim), Slot::Blue, "operation {n}: {}", sim.say.text());
            n += 1;
        }
        assert!(n > 60, "a deploy has more than {n} operations");
    }
}

/// Something else happens at the first moment of waiting.
struct Meanwhile {
    clock: TestClock,
    then: RefCell<Option<Box<dyn FnOnce()>>>,
}

impl Time for Meanwhile {
    fn now(&self) -> Ms {
        self.clock.now()
    }
    fn steady(&self) -> Duration {
        self.clock.steady()
    }
    fn wait(&self, time: Duration) {
        self.clock.advance(time);
        if let Some(then) = self.then.take() {
            then();
        }
    }
}

/// `blancectl rollback` in the last seconds of the watch.
#[test]
fn an_operator_who_asks_at_the_last_moment_is_heard() {
    let sim = after(&[1]);
    sim.settings(&[("VERIFY_API_KEY", "k"), ("VERIFY_MODEL", "m")]);
    sim.world.borrow_mut().back_at_last = true;
    let _ = deploy(&sim.ctl(), order(2));
    assert_eq!(at_rest(&sim), Slot::Blue, "{}", sim.say.text());
}

/// The program was killed while it watched. Whoever asks to go back does not wait for the rest of the five minutes.
#[test]
fn a_rollback_does_not_watch_an_interrupted_deploy_to_its_end() {
    let sim = killed_at(Step::Watch, |_| {}, &order(2));
    let begin = sim.clock.now();
    rollback(&sim.ctl(), None, 5).unwrap();
    assert_eq!(at_rest(&sim), Slot::Blue, "{}", sim.say.text());
    let took = sim.clock.now().since(begin);
    assert!(took < Duration::from_secs(30), "{took:?}");
}

/// The old server has ended meanwhile, and the new one is not good enough.
#[test]
fn nobody_is_sent_back_to_a_server_that_does_not_run() {
    let old = |sim: &Sim| {
        write_log(sim, &lines(sim, 0, 60, GREEN, |n| if n % 5 == 0 { 500 } else { 200 }));
        let mut world = sim.world.borrow_mut();
        world.old_worker = None;
        let old = world.containers.get_mut("core-blue").unwrap();
        (old.status, old.health) = ("exited".to_owned(), String::new());
    };
    let sim = killed_at(Step::Watch, |_| {}, &order(2));
    old(&sim);
    up(&sim.ctl()).unwrap();
    assert_eq!(at_rest(&sim), Slot::Blue, "{}", sim.say.text());

    // It does not start any more either: a server that fails one in five is better than none.
    let sim = killed_at(Step::Watch, |_| {}, &order(2));
    old(&sim);
    sim.world.borrow_mut().broken_start.insert(digest(1));
    up(&sim.ctl()).unwrap_err();
    assert_eq!(sim.world.borrow().nginx, Some(Slot::Green));
    // As soon as it can, it does what was decided.
    sim.world.borrow_mut().broken_start.clear();
    up(&sim.ctl()).unwrap();
    assert_eq!(at_rest(&sim), Slot::Blue);
}

/// The live server is down, and the release that repairs it is there.
#[test]
fn a_repair_goes_live_although_the_old_server_is_dead() {
    let sim = after(&[1]);
    {
        let mut world = sim.world.borrow_mut();
        let old = world.containers.get_mut("core-blue").unwrap();
        (old.status, old.health) = ("exited".to_owned(), String::new());
        world.served = false;
    }
    std::fs::remove_dir_all(sim.path("backup")).unwrap();
    std::fs::create_dir(sim.path("backup")).unwrap();
    let _ = deploy(&sim.ctl(), order(2));
    assert_eq!(at_rest(&sim), Slot::Green, "{}", sim.say.text());
    assert!(!crate::backup::here(&sim.ctl()).unwrap().is_empty());
}

/// Errors that cannot be counted are not the same as no errors.
#[test]
fn a_log_that_cannot_be_read_is_told() {
    let sim = after(&[1]);
    let log = sim.path("logs/edge/access-2026-12-23.log");
    std::fs::create_dir(&log).unwrap();
    std::fs::File::open(&log).unwrap().set_modified(std::time::SystemTime::now() + Duration::from_hours(9)).unwrap();
    deploy(&sim.ctl(), order(2)).unwrap();
    assert_eq!(sim.say.text().matches("cannot be counted").count(), 1, "{}", sim.say.text());
}

/// The clock of the machine is set while a new server is watched, `after` this time and by `hours`.
struct Jumps {
    clock: TestClock,
    at: Ms,
    hours: i64,
}

impl Time for Jumps {
    fn now(&self) -> Ms {
        let now = self.clock.now();
        if now < self.at { now } else { Ms::new(now.get() + self.hours * 3_600_000) }
    }
    fn steady(&self) -> Duration {
        self.clock.now().since(Ms::new(0))
    }
    fn wait(&self, time: Duration) {
        self.clock.advance(time);
    }
}

#[test]
fn a_clock_that_is_set_does_not_end_the_watch_or_hide_errors() {
    for hours in [2, -2] {
        let sim = after(&[1]);
        let begin = sim.clock.now();
        // From the hundredth second on everybody fails.
        let log = lines(&sim, 0, 20, GREEN, |_| 200) + &lines(&sim, 100 + hours * 3600, 200, GREEN, |_| 500);
        write_log(&sim, &log);
        // nginx writes on, with the new time.
        let written = std::time::SystemTime::now() + Duration::from_hours(12);
        let file = std::fs::File::options().write(true).open(sim.path("logs/edge/access-2026-12-23.log")).unwrap();
        file.set_modified(written).unwrap();
        let mut ctl = sim.ctl();
        ctl.time = Box::new(Jumps { clock: sim.clock.clone(), at: at(&sim, 20), hours });
        let _ = deploy(&ctl, order(2));
        assert_eq!(at_rest(&sim), Slot::Blue, "{hours} hours: {}", sim.say.text());
        assert!(sim.clock.now().since(begin) < Duration::from_mins(6), "{hours} hours");
    }
}
