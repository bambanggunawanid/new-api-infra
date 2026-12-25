//! Good releases that the watch must leave alone, whatever else happens on a public address in five minutes.

use std::time::Duration;

use blance_common::Ms;

use super::drive::deploy;
use super::perform_tests::{after, at_rest, order, write_log};
use crate::layout::Slot;
use crate::sim::Sim;
use crate::time::Time as _;

const BLUE: &str = "172.30.2.11";
const GREEN: &str = "172.30.2.12";

struct Ask<'a> {
    /// Seconds from the switch to the end of the answer: nginx writes the line then.
    end: f64,
    who: &'a str,
    path: &'a str,
    status: u16,
    seconds: f64,
}

fn row(sim: &Sim, ask: &Ask<'_>, address: &str) -> String {
    #[expect(clippy::cast_possible_truncation)]
    let at = Ms::new(sim.clock.now().get() + (ask.end * 1000.0) as i64);
    let said = if ask.status == 499 { "-".to_owned() } else { ask.status.to_string() };
    format!(
        "{{\"t\":\"{}\",\"ip\":\"{}\",\"path\":\"{}\",\"st\":{},\"dur\":{:.3},\"ust\":\"{said}\",\"up\":\"{address}:8080\"}}\n",
        at.rfc3339(),
        ask.who,
        ask.path,
        ask.status,
        ask.seconds
    )
}

/// Requests from second `from` to second `to`, `every` so many seconds. `f(n)`: who, status, seconds until the end.
/// Whoever began before the switch is with the old server.
fn flow(sim: &Sim, from: f64, to: f64, every: f64, path: &str, f: impl Fn(u32) -> (String, u16, f64)) -> String {
    let (mut out, mut n, mut begin) = (String::new(), 0, from);
    while begin < to {
        let (who, status, seconds) = f(n);
        let address = if begin < 0.0 { BLUE } else { GREEN };
        out += &row(sim, &Ask { end: begin + seconds, who: &who, path, status, seconds }, address);
        begin += every;
        n += 1;
    }
    out
}

fn run(prepare: impl Fn(&Sim) -> String) -> (Slot, String, Sim) {
    let sim = after(&[1]);
    sim.settings(&[("VERIFY_API_KEY", "k"), ("VERIFY_MODEL", "m")]);
    sim.clock.advance(Duration::from_hours(1));
    let log = prepare(&sim);
    write_log(&sim, &log);
    let _ = deploy(&sim.ctl(), order(2));
    (at_rest(&sim), sim.say.text(), sim)
}

/// A small sure random number, the same each time.
fn dice(seed: u32, n: u32) -> f64 {
    let mut x = (u64::from(seed) << 32 | u64::from(n)).wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    ((x ^ (x >> 31)) >> 11) as f64 / (1_u64 << 53) as f64
}

/// One in ten asks a model that has been paused for days and hears so at once. Answers of the others take their time.
#[test]
fn a_model_that_was_paused_before() {
    for (rate, seed) in [(1.0, 0), (3.0, 1), (3.0, 2), (3.0, 3), (10.0, 4), (10.0, 5)] {
        let (live, said, _) = run(|sim| {
            flow(sim, -600.0, 300.0, 1.0 / rate, "/v1/messages", |n| {
                // Half of them last longer than 12 seconds, one in twenty less than 2.3.
                let long = 12.0 * ((dice(seed, n * 3) + dice(seed, n * 3 + 1) - 1.0) * 2.4).exp();
                let who = format!("p{}", n % 200);
                if dice(seed, n * 3 + 2) < 0.1 { (who, 503, 0.05) } else { (who, 200, long) }
            })
        });
        assert_eq!(live, Slot::Green, "{rate} a second: {said}");
    }
}

/// A program of one customer asks a paused model again and again, since a moment ago. Five others are served.
#[test]
fn one_program_that_loops_on_a_paused_model() {
    let (live, said, _) = run(|sim| {
        flow(sim, -600.0, 300.0, 12.0, "/v1/messages", |n| (format!("p{}", n % 5), 200, 4.0))
            + &flow(sim, 60.0, 300.0, 2.0, "/v1/messages", |_| ("loop".to_owned(), 503, 0.05))
    });
    assert_eq!(live, Slot::Green, "{said}");
}

/// The same when nobody else is there.
#[test]
fn one_program_alone_that_loops_on_a_paused_model() {
    let (live, said, _) = run(|sim| {
        flow(sim, -600.0, -400.0, 40.0, "/v1/messages", |n| (format!("p{}", n % 5), 200, 4.0))
            + &flow(sim, 60.0, 300.0, 2.0, "/v1/messages", |_| ("loop".to_owned(), 503, 0.05))
    });
    assert_eq!(live, Slot::Green, "{said}");
}

/// The batch of a big customer ends just at the switch. The two who loop on a paused model are most of what is left.
#[test]
fn a_big_customer_who_stops() {
    let (live, said, _) = run(|sim| {
        flow(sim, -600.0, -1.0, 1.0, "/v1/messages", |_| ("big".to_owned(), 200, 5.0))
            + &flow(sim, -600.0, 300.0, 20.0, "/v1/messages", |n| (format!("p{}", n % 6), 200, 5.0))
            + &flow(sim, -600.0, 300.0, 10.0, "/v1/messages", |n| (format!("q{}", n % 2), 503, 0.05))
    });
    assert_eq!(live, Slot::Green, "{said}");
}

/// Somebody tries stolen keys through a new address each time, and a dozen customers go on.
#[test]
fn thieves_with_many_addresses() {
    let (live, said, _) = run(|sim| {
        flow(sim, -600.0, 300.0, 5.0, "/v1/messages", |n| (format!("p{}", n % 14), 200, 8.0))
            + &flow(sim, 30.0, 200.0, 0.5, "/v1/models", |n| (format!("t{n}"), 401, 0.01))
    });
    assert_eq!(live, Slot::Green, "{said}");
}

/// The maker of the model is slow since the switch. Programs give up after a minute, also with the old server.
#[test]
fn a_maker_that_is_slow() {
    let (live, said, sim) = run(|sim| {
        sim.world.borrow_mut().makers_slow = true;
        flow(sim, -600.0, 0.0, 2.0, "/v1/messages", |n| (format!("p{}", n % 50), 200, 8.0))
            + &flow(sim, 0.0, 300.0, 2.0, "/v1/messages", |n| (format!("p{}", n % 50), 499, 60.0))
    });
    drop(sim);
    assert_eq!(live, Slot::Green, "{said}");
}

/// The maker refuses two of three requests since the switch, whoever asks. The test question of the old server had luck.
#[test]
fn a_maker_that_is_overloaded_in_part() {
    let (live, said, sim) = run(|sim| {
        sim.world.borrow_mut().old_answers = vec![200, 200, 529, 529];
        flow(sim, -600.0, 0.0, 1.0, "/v1/messages", |n| (format!("p{}", n % 50), 200, 8.0))
            + &flow(sim, 0.0, 300.0, 1.0, "/v1/messages", |n| {
                let who = format!("p{}", n % 50);
                if n % 3 == 0 { (who, 200, 8.0) } else { (who, 529, 1.0) }
            })
    });
    assert_eq!(live, Slot::Green, "{} questions: {said}", sim.world.borrow().asked);
}

/// Only the maker behind the other format is down. The test question is about a model of the first one, so nobody can tell
/// this from a release that breaks the format. It goes back, and the runbook says what to do then.
#[test]
fn a_maker_of_one_format_is_down() {
    let (live, said, _) = run(|sim| {
        flow(sim, -600.0, 300.0, 1.0, "/v1/messages", |n| (format!("p{}", n % 50), 200, 8.0))
            + &flow(sim, -600.0, 0.0, 5.0, "/v1/chat/completions", |n| (format!("c{}", n % 20), 200, 8.0))
            + &flow(sim, 0.0, 300.0, 5.0, "/v1/chat/completions", |n| (format!("c{}", n % 20), 503, 2.0))
    });
    assert_eq!(live, Slot::Blue, "{said}");
}

/// One in two hundred requests hits an old fault of ours, in both versions.
#[test]
fn the_same_small_share_of_errors() {
    for seed in 0..12 {
        let (live, said, _) = run(|sim| {
            flow(sim, -600.0, 300.0, 0.5, "/v1/messages", |n| {
                (format!("p{}", n % 100), if dice(seed, n) < 0.005 { 500 } else { 200 }, 3.0)
            })
        });
        assert_eq!(live, Slot::Green, "{seed}: {said}");
    }
}

/// One customer sends a request that no version understands, again and again.
#[test]
fn one_program_that_loops_on_an_old_fault() {
    let (live, said, _) = run(|sim| {
        flow(sim, -600.0, 300.0, 1.0, "/v1/messages", |n| (format!("p{}", n % 40), 200, 8.0))
            + &flow(sim, -300.0, 300.0, 5.0, "/v1/messages", |_| ("loop".to_owned(), 500, 0.05))
    });
    assert_eq!(live, Slot::Green, "{said}");
}

/// Whatever happens at the same time, the watch ends in time and asks few questions that cost money.
#[test]
fn the_watch_always_ends() {
    struct Busy {
        sim: Sim,
        seed: u32,
        waits: std::cell::Cell<u32>,
        /// Not before the switch.
        from: Ms,
    }
    impl crate::time::Time for Busy {
        fn now(&self) -> Ms {
            self.sim.clock.now()
        }
        fn steady(&self) -> Duration {
            self.sim.clock.steady()
        }
        fn wait(&self, time: Duration) {
            self.sim.clock.advance(time);
            let n = self.waits.get();
            self.waits.set(n + 1);
            let mut world = self.sim.world.borrow_mut();
            if self.now() < self.from {
                return;
            }
            let dice = |k| dice(self.seed, n * 8 + k);
            world.stopped ^= dice(0) < 0.3;
            world.makers_down ^= dice(1) < 0.2;
            world.makers_slow = self.seed.is_multiple_of(5) && dice(2) < 0.2;
            world.ready = dice(3) < 0.8;
        }
    }
    let mut most = (0, Duration::ZERO, 0);
    for seed in 0..30 {
        let sim = after(&[1]);
        sim.settings(&[("VERIFY_API_KEY", "k"), ("VERIFY_MODEL", "m")]);
        sim.clock.advance(Duration::from_hours(1));
        let kinds = [200, 200, 503, 499, 401, 500];
        let variety = if seed % 2 == 0 { 4.0 } else { 6.0 };
        let log = flow(&sim, -300.0, 700.0, 1.0, "/v1/messages", |n| {
            let at = dice(seed, n / 40) * variety;
            let kind = (0_u8..).zip(kinds).find(|(k, _)| at < f64::from(*k) + 1.0).unwrap().1;
            let kind = if dice(seed, n + 9999) < 0.3 { 200 } else { kind };
            (format!("p{}", n % 60), kind, if kind == 499 { 40.0 } else { 3.0 })
        });
        write_log(&sim, &log);
        let mut ctl = sim.ctl();
        let begin = sim.clock.now();
        ctl.time = Box::new(Busy { sim: sim.clone(), seed, waits: 0.into(), from: begin });
        let _ = deploy(&ctl, order(2));
        let took = sim.clock.now().since(begin);
        let asked = sim.world.borrow().asked;
        most = (most.0.max(asked), most.1.max(took), most.2 + u32::from(at_rest(&sim) == Slot::Green));
    }
    eprintln!("most {most:?}");
    assert!(most.0 <= 10 && most.1 < Duration::from_mins(12), "{most:?}");
}

/// An operator stops everything a minute after the switch and lets the customers in again a minute later. A model is paused
/// all the time.
#[test]
fn a_stop_during_the_watch() {
    struct Stops(Sim, Ms, Ms);
    impl crate::time::Time for Stops {
        fn now(&self) -> Ms {
            self.0.clock.now()
        }
        fn steady(&self) -> Duration {
            self.0.clock.steady()
        }
        fn wait(&self, time: Duration) {
            self.0.clock.advance(time);
            let now = self.now();
            self.0.world.borrow_mut().stopped = now >= self.1 && now < self.2;
        }
    }
    for lifted in [120.0, 200.0, 280.0] {
        let sim = after(&[1]);
        sim.settings(&[("VERIFY_API_KEY", "k"), ("VERIFY_MODEL", "m")]);
        sim.clock.advance(Duration::from_hours(1));
        let log = flow(&sim, -600.0, 0.0, 0.5, "/v1/messages", |n| {
            if n % 10 == 0 { (format!("q{}", n % 30), 503, 0.05) } else { (format!("p{}", n % 60), 200, 12.0) }
        }) + &flow(&sim, 0.0, 300.0, 0.5, "/v1/messages", |n| {
            let stopped = (60.0..lifted).contains(&(f64::from(n) / 2.0));
            if n % 10 == 0 || stopped {
                (format!("q{}", n % 30), 503, 0.05)
            } else {
                (format!("p{}", n % 60), 200, 12.0)
            }
        });
        write_log(&sim, &log);
        let at = |seconds: f64| sim.clock.now().plus(Duration::from_secs_f64(seconds));
        let mut ctl = sim.ctl();
        ctl.time = Box::new(Stops(sim.clone(), at(60.0), at(lifted)));
        let _ = deploy(&ctl, order(2));
        assert_eq!(at_rest(&sim), Slot::Green, "{lifted}: {}", sim.say.text());
    }
}
