//! Bad releases that must not stay, seen in small shops, by large customers and in mixtures.

use std::time::Duration;

use super::drive::deploy;
use super::machine::Order;
use super::perform_tests::{after, at_rest, order, write_log};
use crate::accesslog::tests::asked;
use crate::layout::Slot;
use crate::sim::Sim;
use crate::time::Time as _;

const BLUE: &str = "172.30.2.11";
const GREEN: &str = "172.30.2.12";
const CHAT: &str = "/v1/messages";

fn ask(sim: &Sim, second: i64, who: &str, path: &str, status: u16) -> String {
    let at = blance_common::Ms::new(sim.clock.now().get() + second * 1000);
    let address = if second < 0 { BLUE } else { GREEN };
    asked(at, path, status, if status == 499 { 35 } else { 1 }, address).replace("203.0.113.9", who)
}

/// `people` ask every `every` seconds from ten minutes before the switch to the end of the watch. `status(who, n, second)`
/// is what they get after the switch; before it everybody is served.
fn shop(sim: &Sim, people: i64, every: usize, path: &str, status: impl Fn(i64, i64, i64) -> u16) -> String {
    let mut out = String::new();
    for who in 0..people {
        let first = -600 + who * 7 % i64::try_from(every).unwrap();
        for (n, second) in (0..).zip((first..299).step_by(every)) {
            let status = if second < 0 { 200 } else { status(who, n, second) };
            out += &ask(sim, second, &format!("198.51.100.{who}"), path, status);
        }
    }
    out
}

/// nginx writes to the end of the watch.
fn log_to_the_end(sim: &Sim, text: &str) {
    write_log(sim, text);
    let file = std::fs::File::options().write(true).open(sim.path("logs/edge/access-2026-12-23.log")).unwrap();
    file.set_modified(std::time::SystemTime::now() + Duration::from_hours(12)).unwrap();
}

fn run(key: bool, order: Order, log: impl Fn(&Sim) -> String) -> (Slot, String) {
    let sim = after(&[1]);
    if key {
        sim.settings(&[("VERIFY_API_KEY", "k"), ("VERIFY_MODEL", "m")]);
    }
    sim.clock.advance(Duration::from_hours(1));
    log_to_the_end(&sim, &log(&sim));
    let _ = deploy(&sim.ctl(), order);
    (at_rest(&sim), sim.say.text())
}

fn goes_back(key: bool, log: impl Fn(&Sim) -> String) {
    let (live, said) = run(key, order(2), log);
    assert_eq!(live, Slot::Blue, "{said}");
}

/// The limit of a minute has become much too low: each customer gets one answer a minute and then 429. The test question
/// is the only one of its customer and succeeds.
#[test]
fn limit_much_too_low() {
    goes_back(true, |sim| shop(sim, 20, 5, CHAT, |_, _, second| if second % 60 < 5 { 200 } else { 429 }));
}

/// Requests with tools are not understood any more. Coding tools send small ones without tools between them.
#[test]
fn requests_with_tools_are_refused() {
    goes_back(true, |sim| shop(sim, 20, 10, CHAT, |_, n, _| if n % 4 == 0 { 200 } else { 400 }));
}

/// The same in a shop with four customers.
#[test]
fn requests_with_tools_are_refused_small_shop() {
    goes_back(true, |sim| shop(sim, 4, 30, CHAT, |_, n, _| if n % 4 == 0 { 200 } else { 400 }));
}

/// Requests with tools give 500, and one large customer without tools makes nearly all requests.
#[test]
fn a_large_customer_hides_errors_of_all_others() {
    goes_back(true, |sim| {
        let large = (-600 * 12..299 * 12).map(|n: i64| ask(sim, n.div_euclid(12), "192.0.2.1", CHAT, 200));
        shop(sim, 5, 30, CHAT, |_, n, _| if n % 4 == 0 { 200 } else { 500 }) + &large.collect::<String>()
    });
}

/// Counting works, the question itself is refused.
#[test]
fn count_tokens_hides_messages() {
    for status in [400, 503] {
        let (live, said) = run(false, order(2), |sim| {
            shop(sim, 10, 20, CHAT, |_, _, _| status) + &shop(sim, 10, 10, "/v1/messages/count_tokens", |_, _, _| 200)
        });
        assert_eq!(live, Slot::Blue, "{status}: {said}");
    }
}

/// It begins in the last minute.
#[test]
fn late_in_the_last_minute() {
    for status in [400, 503, 500] {
        let (live, said) =
            run(false, order(2), |sim| shop(sim, 20, 10, CHAT, |_, _, second| if second < 235 { 200 } else { status }));
        assert_eq!(live, Slot::Blue, "{status}: {said}");
    }
}

/// Programs whose address has no /v1.
#[test]
fn the_short_address_is_gone() {
    goes_back(true, |sim| {
        shop(sim, 20, 10, CHAT, |_, _, _| 200) + &shop(sim, 10, 20, "/chat/completions", |_, _, _| 404)
    });
}

/// The pages of the account answer 404 or 403, only the sign-in page is there.
#[test]
fn the_pages_of_the_account_are_gone() {
    goes_back(true, |sim| shop(sim, 20, 10, CHAT, |_, _, _| 200) + &shop(sim, 8, 40, "/app/requests", |_, _, _| 403));
}

/// The programs of the shop cannot renew their sign-in.
#[test]
fn sign_in_of_programs() {
    goes_back(true, |sim| shop(sim, 20, 10, CHAT, |_, _, _| 200) + &shop(sim, 8, 50, "/oauth/token", |_, _, _| 400));
}

/// A busy day: hundreds of visitors look at the public pages, each at several.
#[test]
fn visitors_push_customers_out_of_the_memory() {
    goes_back(false, |sim| {
        let pages = ["/", "/apps", "/docs/", "/docs/keys", "/docs/prices", "/docs/tools", "/terms", "/privacy"];
        let visitors: String = (0..300)
            .flat_map(|who: i64| {
                let name = format!("192.0.2.{who}");
                pages.map(|page| ask(sim, -590 + who, &name, page, 200))
            })
            .collect();
        // Each customer asked once before the switch.
        let known = (0..40).map(|who| ask(sim, -300 + who, &format!("198.51.100.{who}"), CHAT, 200));
        let refused = shop(sim, 40, 100, CHAT, |_, _, _| 401);
        let refused = refused.lines().filter(|line| line.contains(GREEN)).map(|line| format!("{line}\n"));
        visitors + &known.chain(refused).collect::<String>()
    });
}

/// The maker is overloaded for a moment in the first minutes; from the third minute on the new server is full.
#[test]
fn a_short_outage_excuses_the_rest() {
    for status in [400, 429] {
        let sim = after(&[1]);
        sim.settings(&[("VERIFY_API_KEY", "k"), ("VERIFY_MODEL", "m")]);
        sim.world.borrow_mut().old_answers = vec![200, 529];
        sim.clock.advance(Duration::from_hours(1));
        let log = shop(&sim, 20, 10, CHAT, |_, _, s| {
            if s < 65 {
                529
            } else if s < 130 {
                200
            } else {
                status
            }
        });
        log_to_the_end(&sim, &log);
        let _ = deploy(&sim.ctl(), order(2));
        assert_eq!(at_rest(&sim), Slot::Blue, "{status}: {}", sim.say.text());
    }
}

/// 503 for a quarter, 400 for a third, 500 for one in fifty.
#[test]
fn a_quarter_and_a_third() {
    goes_back(true, |sim| {
        shop(sim, 20, 5, CHAT, |_, n, _| match n * 7 % 12 {
            0..3 => 503,
            3..7 => 400,
            _ => 200,
        })
    });
}

/// A maker other than the one of the test question refuses most requests, since long before the switch.
#[test]
fn a_maker_that_was_overloaded_before() {
    for seed in 0..12 {
        let (live, said) = run(true, order(2), |sim| {
            let busy = |who: i64, second: i64| if dice(seed, who, second) < 700 { 529 } else { 200 };
            let asks = (-600..299).filter(|second| second % 5 == 0);
            asks.map(|n: i64| ask(sim, n, &format!("198.51.100.{}", n.rem_euclid(60) / 5), CHAT, busy(n % 7, n)))
                .collect()
        });
        assert_eq!(live, Slot::Green, "{seed}: {said}");
    }
}

fn dice(seed: i64, who: i64, second: i64) -> u64 {
    let mut x = (seed * 1_000_003 + who * 7919 + second).cast_unsigned().wrapping_mul(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    (x ^ (x >> 31)) % 1000
}

/// Good releases: customers come and go at random, 5 % of the questions are wrong, some people mistype their password, and
/// some programs run against their limit all the time.
#[test]
fn customers_who_come_and_go() {
    let mut back = Vec::new();
    for (people, busy) in [(2, 30), (3, 40), (6, 15), (12, 20), (40, 10), (150, 5)] {
        for seed in 0..4_i64 {
            let (live, said) = run(true, order(2), |sim| {
                let mut out = String::new();
                for second in (-600..299).step_by(2) {
                    for who in 0..people {
                        if dice(seed, who, second) >= busy {
                            continue;
                        }
                        let name = format!("198.51.100.{who}");
                        let status = match dice(seed + 77, who, second) {
                            _ if who % 5 == 4 && second % 60 > 25 => 429,
                            0..30 => 400,
                            30..50 => 429,
                            _ => 200,
                        };
                        out += &ask(sim, second, &name, CHAT, status);
                        if dice(seed + 99, who, second) < 100 {
                            let status = if dice(seed + 55, who, second) < 400 { 422 } else { 303 };
                            out += &ask(sim, second, &name, "/login", 200).replace("POST", "GET");
                            out += &ask(sim, second + 1, &name, "/login", status);
                        }
                    }
                }
                out
            });
            if live == Slot::Blue {
                back.push((people, seed, said.lines().find(|l| l.contains("failed")).map(str::to_owned)));
            }
        }
    }
    // Three customers of six had one single question just then, and it was wrong. That was so before too.
    assert!(back.len() <= 1, "{back:#?}");
}
