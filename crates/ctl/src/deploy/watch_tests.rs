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
    // nginx writes to the end of the watch.
    let file = std::fs::File::options().write(true).open(sim.path("logs/edge/access-2026-12-23.log")).unwrap();
    file.set_modified(std::time::SystemTime::now() + Duration::from_hours(12)).unwrap();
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
}

/// One call of one program, which tries three times by itself, was all that failed on the old server at night. The same
/// customer comes back.
#[test]
fn one_call_with_its_repeats_excuses_nobody() {
    for bad in [500, 503] {
        let (live, said) = with_log(|sim| {
            let ask = |from: i64, count: i64, address: &str, status: fn(i64) -> bool| -> String {
                let status = |n: i64| if status(n) { bad } else { 200 };
                (0..count).map(|n| asked(at(sim, from + n), "/v1/messages", status(n), 1, address)).collect()
            };
            ask(-60, 4, BLUE, |n| n < 3) + &ask(0, 60, GREEN, |_| true)
        });
        assert_eq!(live, Slot::Blue, "{bad}: {said}");
    }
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

/// One call and its two repeats fail in a part that few use, among hundreds that are served.
#[test]
fn one_call_with_its_repeats_does_not_send_a_good_release_back() {
    for bad in [500, 503] {
        let (live, said) = with_log(|sim| {
            let few = |from: i64, count: i64, address: &str, status: u16| -> String {
                (0..count).map(|n| asked(at(sim, from + n), "/v1/chat/completions", status, 1, address)).collect()
            };
            lines(sim, -300, 280, BLUE, |_| 200)
                + &few(-200, 5, BLUE, 200)
                + &lines(sim, 0, 280, GREEN, |_| 200)
                + &few(200, 3, GREEN, bad)
        });
        assert_eq!(live, Slot::Green, "{bad}: {said}");
    }
}

/// What a scanner looks for is not there, and it asks quickly.
fn scan(sim: &Sim) -> String {
    (0..400).map(|n| asked(at(sim, n / 4), &format!("/old/backup{n}"), 404, 0, GREEN)).collect()
}

/// Neither a scanner nor a program whose key is at its cap says anything about a release, and none of them hides anything.
#[test]
fn who_is_refused_decides_nothing() {
    let cap =
        |sim: &Sim| -> String { (0..300).map(|n| asked(at(sim, n / 4), "/v1/messages", 402, 0, GREEN)).collect() };
    let noises: [&dyn Fn(&Sim) -> String; 2] = [&scan, &cap];
    for noise in noises {
        for (status, live) in [(200, Slot::Green), (500, Slot::Blue), (503, Slot::Blue)] {
            let (is, said) = with_log(|sim| {
                lines(sim, -300, 100, BLUE, |_| 200) + &lines(sim, 0, 40, GREEN, |_| status) + &noise(sim)
            });
            assert_eq!(is, live, "{status}: {said}");
        }
    }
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
        let wrong = |n: i64| asked(at(sim, n), "/v1/messages", 401, 0, GREEN);
        lines(sim, -300, 100, BLUE, |_| 200)
            + &lines(sim, 0, 20, GREEN, |_| 200)
            + &(0..80).map(wrong).collect::<String>()
    });
    assert_eq!(live, Slot::Green, "{said}");
    // Thieves who try keys come from many places, at an hour when nobody else is there.
    let (live, said) = with_log(|sim| lines(sim, -300, 5, BLUE, |_| 200) + &lines(sim, 0, 30, GREEN, |_| 401));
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

/// The operator stopped everything, sees the repair live, and lets the customers in again: before the watch begins, while it
/// lasts, or not at all. When the repair turns them away also then, it goes back.
#[test]
fn a_repair_stays_when_the_stop_is_lifted() {
    for lifted in [3, 100, 102] {
        for good in [true, false] {
            let sim = after(&[1]);
            sim.clock.advance(Duration::from_hours(1));
            sim.world.borrow_mut().stopped = true;
            let log = lines(&sim, -300, 280, BLUE, |_| 200)
                + &lines(&sim, -20, 20, BLUE, |_| 503)
                + &lines(&sim, 0, 290, GREEN, |n| if n < lifted || !good { 503 } else { 200 });
            write_log(&sim, &log);
            let mut ctl = sim.ctl();
            ctl.time = Box::new(Lifts { sim: sim.clone(), at: at(&sim, lifted) });
            let _ = deploy(&ctl, order(2));
            assert_eq!(at_rest(&sim), if good { Slot::Green } else { Slot::Blue }, "{lifted}: {}", sim.say.text());
        }
    }
}

struct Lifts {
    sim: Sim,
    at: Ms,
}

impl Time for Lifts {
    fn now(&self) -> Ms {
        self.sim.clock.now()
    }
    fn steady(&self) -> Duration {
        self.sim.clock.steady()
    }
    fn wait(&self, time: Duration) {
        self.sim.clock.advance(time);
        if self.sim.clock.now() >= self.at {
            self.sim.world.borrow_mut().stopped = false;
        }
    }
}

/// The makers of the models break down just after the switch. The old server could not answer either.
#[test]
fn an_outage_of_the_makers_does_not_send_a_good_release_back() {
    for (asks, down, errors, live) in [
        (true, true, 0, Slot::Green),
        // The old server gets its answers: this one is broken.
        (true, false, 0, Slot::Blue),
        // Without a test key nobody knows.
        (false, true, 0, Slot::Blue),
        // An outage excuses no errors of ours.
        (true, true, 10, Slot::Blue),
    ] {
        let sim = killed_at(
            Step::Watch,
            |sim| {
                if asks {
                    sim.settings(&[("VERIFY_API_KEY", "k"), ("VERIFY_MODEL", "m")]);
                }
                write_log(sim, &lines(sim, -300, 200, BLUE, |_| 200));
            },
            &order(2),
        );
        sim.world.borrow_mut().makers_down = down;
        write_log(&sim, &lines(&sim, 0, 100, GREEN, |n| if n >= 100 - errors { 500 } else { 503 }));
        let _ = up(&sim.ctl());
        assert_eq!(at_rest(&sim), live, "{asks} {down} {errors}: {}", sim.say.text());
        assert!(sim.say.text().matches("The old server does the same").count() <= 1, "{}", sim.say.text());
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

/// The program was killed on the way back, and somebody types `blancectl rollback`. That is what happens already.
#[test]
fn a_rollback_ends_a_way_back_that_was_interrupted() {
    let bad = |sim: &Sim| write_log(sim, &lines(sim, 0, 60, GREEN, |_| 500));
    for step in [Step::Back, Step::BackJobs] {
        let sim = killed_at(step, bad, &order(2));
        rollback(&sim.ctl(), None, 5).unwrap();
        assert_eq!(at_rest(&sim), Slot::Blue, "{}", sim.say.text());
        assert!(!sim.path("go-back").exists());
        // The next deploy is not turned round by an old question.
        write_log(&sim, "");
        deploy(&sim.ctl(), order(3)).unwrap();
        assert_eq!(at_rest(&sim), Slot::Green, "{}", sim.say.text());
    }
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

/// 200 before the switch and `status` after it: `customers` ask every 20 seconds for `path`, until second `good` with success.
fn turns(sim: &Sim, customers: i64, path: &str, good: i64, status: u16) -> String {
    let ask = |second: i64, who: i64, status: u16, address: &str| {
        let seconds = if status == 499 { 35 } else { 1 };
        asked(at(sim, second), path, status, seconds, address).replace("203.0.113.9", &format!("198.51.100.{who}"))
    };
    let all =
        |from: i64| (0..14).flat_map(move |round| (0..customers).map(move |who| (from + round * 20 + who % 20, who)));
    all(-300).map(|(second, who)| ask(second, who, 200, BLUE)).collect::<String>()
        + &all(1)
            .map(|(second, who)| ask(second, who, if second < good { 200 } else { status }, GREEN))
            .collect::<String>()
}

/// A mistake in reading requests, in credit or in limits looks like a mistake of the customer: 400, 402, 429.
#[test]
fn a_release_that_calls_every_customer_wrong_goes_back() {
    for status in [400, 401, 402, 403, 404, 413, 422, 429] {
        let (live, said) = with_log(|sim| turns(sim, 5, "/v1/messages", 0, status));
        assert_eq!(live, Slot::Blue, "{status}: {said}");
    }
    // Only one of two formats, and the other one is used more.
    let (live, said) =
        with_log(|sim| turns(sim, 20, "/v1/messages", 300, 200) + &turns(sim, 5, "/v1/chat/completions", 0, 400));
    assert_eq!(live, Slot::Blue, "{said}");
}

/// Programs that run somewhere in a cloud have another address for each request, so the old server knew none of them.
#[test]
fn a_closed_door_is_seen_also_when_nobody_is_known() {
    for (status, seconds) in [(503, 0), (499, 40)] {
        let (live, said) = with_log(|sim| {
            let ask = |n: i64, address: &str, status: u16, seconds: u32| {
                let who = format!("2001:db8::{:x}", n + 1000);
                asked(at(sim, n), "/v1/messages", status, seconds, address).replace("203.0.113.9", &who)
            };
            let before: String = (-300..0).map(|n| ask(n, BLUE, 200, 4)).collect();
            before + &(0..300).map(|n| ask(n, GREEN, status, seconds)).collect::<String>()
        });
        assert_eq!(live, Slot::Blue, "{status}: {said}");
    }
}

/// Coding tools ask for `/api/hello` first and browsers with OPTIONS. Both get their answer without a key.
#[test]
fn answers_without_a_key_do_not_hide_that_all_keys_are_refused() {
    for (method, path, status) in [("GET", "/api/hello", 200), ("OPTIONS", "/v1/messages", 204)] {
        let (live, said) = with_log(|sim| {
            let first: String = (0..20)
                .map(|who| {
                    asked(at(sim, who), path, status, 0, GREEN)
                        .replace("203.0.113.9", &format!("198.51.100.{who}"))
                        .replace("POST", method)
                })
                .collect();
            turns(sim, 20, "/v1/messages", 0, 401) + &first
        });
        assert_eq!(live, Slot::Blue, "{path}: {said}");
    }
}

/// What happens every day: some reach their cap, and strangers try keys.
#[test]
fn a_few_refused_customers_do_not_send_a_good_release_back() {
    let (live, said) = with_log(|sim| {
        let others = turns(sim, 5, "/v1/messages", 300, 200);
        let two = (0..40).map(|n| asked(at(sim, n * 7), "/v1/messages", 402, 0, GREEN)).enumerate();
        let two: String = two.map(|(n, l)| l.replace("203.0.113.9", &format!("198.51.100.{}", 50 + n % 2))).collect();
        let before = lines(sim, -400, 100, BLUE, |_| 200);
        before + &others + &two + &lines(sim, 0, 30, GREEN, |_| 401)
    });
    assert_eq!(live, Slot::Green, "{said}");
}

/// Everybody opens the page of the sign-in and nobody gets through it. A few hundred others are served.
#[test]
fn a_sign_in_that_fails_for_everybody_goes_back() {
    let (live, said) = with_log(|sim| {
        let page = |n: i64| asked(at(sim, n * 10), "/login", 200, 0, GREEN);
        let send = |n: i64| asked(at(sim, 70 + n * 60), "/login", 500, 0, GREEN);
        turns(sim, 20, "/v1/messages", 300, 200)
            + &(0..6).map(page).collect::<String>()
            + &(0..4).map(send).collect::<String>()
    });
    assert_eq!(live, Slot::Blue, "{said}");
}

/// At night: ten are served, and from then on nobody. One call with its repeats had failed before.
#[test]
fn nine_failures_of_nineteen_at_night_are_enough() {
    let (live, said) = with_log(|sim| {
        let before: String =
            (0..4).map(|n| asked(at(sim, n - 60), "/v1/messages", if n < 3 { 500 } else { 200 }, 1, BLUE)).collect();
        let now = |n: i64| line(at(sim, n * 14), if n < 10 { 200 } else { 500 }, GREEN);
        before + &(0..19).map(now).collect::<String>()
    });
    assert_eq!(live, Slot::Blue, "{said}");
}

/// Places for requests are not given back, or connections run out: it begins well and is full after three minutes.
#[test]
fn a_server_that_is_full_at_the_end_goes_back() {
    for status in [503, 499, 400] {
        let (live, said) = with_log(|sim| turns(sim, 20, "/v1/messages", 170, status));
        assert_eq!(live, Slot::Blue, "{status}: {said}");
    }
    let (live, said) = with_log(|sim| turns(sim, 20, "/v1/messages", 300, 200));
    assert_eq!(live, Slot::Green, "{said}");
}
