//! Machines that come and go, and one bucket that outlives them.

use std::time::Duration;

use super::restore::{Wish, maintenance, restore};
use super::tests::wish;
use super::{continuous, drill, here, list, now};
use crate::deploy::drive::{deploy, rollback};
use crate::deploy::machine::{Kind, Order};
use crate::deploy::perform_tests::{at_rest, order};
use crate::machine::{down, restart, up};
use crate::release::tests::{digest, release};
use crate::sim::{Fuse, Sim};
use crate::time::Time as _;
use crate::verify::{self, Scope};

const FUSES: [fn(u64) -> Fuse; 2] = [Fuse::KillAt, Fuse::FailAt];

fn copy_to(sim: &Sim, bucket: &str) {
    let pin = format!("0.5.21@sha256:{}", "a".repeat(64));
    sim.settings(&[
        ("LITESTREAM_ACCESS_KEY_ID", "id"),
        ("LITESTREAM_SECRET_ACCESS_KEY", "secret"),
        ("R2_ENDPOINT", "https://account.example.com"),
        ("R2_BUCKET", bucket),
        ("LITESTREAM_PIN", &pin),
    ]);
}

/// A machine with these settings where nothing was deployed.
fn bare(bucket: &str) -> Sim {
    let sim = Sim::new();
    sim.publish(&(1..=9).map(release).collect::<Vec<_>>());
    copy_to(&sim, bucket);
    sim
}

fn write(sim: &Sim, text: &str) {
    std::fs::write(sim.path("data/blance.db"), text).unwrap();
    sim.copied();
    sim.clock.advance(Duration::from_mins(10));
}

/// A shop whose continuous copy knows "monday" and "tuesday".
fn shop() -> Sim {
    let sim = bare("live");
    deploy(&sim.ctl(), order(1)).unwrap();
    assert!(sim.copying(), "an empty bucket takes the first database");
    write(&sim, "monday");
    write(&sim, "tuesday");
    sim
}

/// The machine is lost. The next one has the same settings and the same bucket.
fn next_machine(lost: &Sim) -> Sim {
    let sim = bare("live");
    sim.clock.set(lost.clock.now());
    sim.world.borrow_mut().buckets.clone_from(&lost.world.borrow().buckets);
    sim
}

/// The same after its first deploy, with the empty database that the server makes.
fn started(lost: &Sim) -> Sim {
    let sim = next_machine(lost);
    deploy(&sim.ctl(), order(1)).unwrap();
    assert_eq!(sim.read("data/blance.db"), "empty");
    sim
}

fn back(sim: &Sim) -> Wish {
    Wish { key_file: None, ..wish(sim, continuous::NAME) }
}

fn again(sim: &Sim, infra: bool) -> Order {
    let release = sim.ctl().state().unwrap().live_release().unwrap().clone();
    Order { kind: Kind::Same, infra, release, ..order(1) }
}

/// The copy runs and is the one of the database that is here.
fn is_whole(sim: &Sim) {
    assert!(sim.copying());
    sim.copied();
    assert_eq!(sim.newest("live").unwrap(), sim.read("data/blance.db"));
}

#[test]
fn a_new_machine_does_not_overwrite_the_copy_of_the_lost_one() {
    let lost = shop();
    let sim = started(&lost);
    let waits = |sim: &Sim| {
        assert!(!sim.copying());
        assert_eq!(sim.world.borrow().buckets, lost.world.borrow().buckets);
        at_rest(sim);
    };
    let text = sim.say.text();
    let end = text.rsplit("is live.").next().unwrap();
    assert!(end.contains("ATTENTION: The continuous copy waits"), "{text}");
    assert!(end.contains("blancectl restore continuous --operator"), "{text}");
    assert!(end.contains("blancectl restart litestream --new-copy"), "{text}");
    waits(&sim);

    // Nothing of every day changes that.
    deploy(&sim.ctl(), order(2)).unwrap();
    waits(&sim);
    deploy(&sim.ctl(), again(&sim, false)).unwrap();
    deploy(&sim.ctl(), again(&sim, true)).unwrap();
    waits(&sim);
    rollback(&sim.ctl(), None, 300).unwrap();
    waits(&sim);
    down(&sim.ctl()).unwrap();
    up(&sim.ctl()).unwrap();
    assert!(sim.say.text().rsplit("Everything runs.").next().unwrap().contains("ATTENTION"));
    assert!(restart(&sim.ctl(), "litestream", false).unwrap_err().what.contains("copy of another database"));
    waits(&sim);

    // It is a clear warning, and not a fault that somebody repairs with `up`.
    verify::run(&sim.ctl(), Scope::Local).unwrap();
    let line = sim.say.text().lines().find(|line| line.contains("07 containers")).unwrap().to_owned();
    assert!(line.starts_with("WARN") && line.contains("The continuous copy waits"), "{line}");
    sim.telegram.borrow_mut().clear();
    sim.clock.advance(Duration::from_hours(1));
    crate::watch::once(&sim.ctl()).unwrap();
    let told = sim.telegram.borrow().concat();
    assert!(told.contains("The continuous copy waits") && told.contains("restore continuous"), "{told}");
    now(&sim.ctl()).unwrap();
    drill::drill(&sim.ctl(), None).unwrap();
    assert!(sim.say.text().contains("no copy was opened"), "the copy of another database proves nothing here");
}

#[test]
fn the_newest_state_comes_back_without_a_key_and_the_copy_goes_on() {
    let sim = started(&shop());
    list(&sim.ctl()).unwrap();
    assert!(sim.say.text().contains("WIB  continuous"), "{}", sim.say.text());
    restore(&sim.ctl(), &back(&sim)).unwrap();
    assert_eq!(sim.read("data/blance.db"), "tuesday cleaned for budi");
    at_rest(&sim);
    is_whole(&sim);
    deploy(&sim.ctl(), order(2)).unwrap();
    is_whole(&sim);
    assert!(!sim.say.text().rsplit("is live.").next().unwrap().contains("ATTENTION"));
    now(&sim.ctl()).unwrap();
    drill::drill(&sim.ctl(), None).unwrap();
    assert!(sim.say.text().ends_with("The drill passed."));
}

#[test]
fn after_a_nightly_copy_on_a_new_machine_the_continuous_one_begins_again() {
    let lost = shop();
    now(&lost.ctl()).unwrap();
    let copy = here(&lost.ctl()).unwrap().remove(0);
    let sim = started(&lost);
    let file = sim.path("from-the-second-place.age");
    std::fs::copy(&copy.path, &file).unwrap();
    let mut wish = wish(&sim, file.to_str().unwrap());
    std::fs::write(wish.key_file.as_ref().unwrap(), lost.backup_key.expose()).unwrap();
    wish.yes = true;
    restore(&sim.ctl(), &wish).unwrap();
    assert_eq!(sim.read("data/blance.db"), "tuesday cleaned for budi");
    is_whole(&sim);
}

#[test]
fn a_new_copy_begins_only_on_purpose() {
    let sim = started(&shop());
    assert!(restart(&sim.ctl(), "cloudflared", true).is_err());
    restart(&sim.ctl(), "litestream", true).unwrap();
    is_whole(&sim);
    restart(&sim.ctl(), "litestream", false).unwrap();
    up(&sim.ctl()).unwrap();
    is_whole(&sim);
}

#[test]
fn a_moment_before_the_damage_comes_back() {
    let sim = shop();
    let monday = sim.world.borrow().buckets["live"].iter().find(|(_, text)| text == "monday").unwrap().0;
    let before = monday.plus(Duration::from_mins(5));
    let at = |text: &str| Wish { at: Some(text.to_owned()), ..back(&sim) };
    for (text, why) in
        [("yesterday", "no moment"), ("2099-01-01 00:00", "no moment"), ("2020-01-01 00:00", "has nothing from")]
    {
        let error = restore(&sim.ctl(), &at(text)).unwrap_err();
        assert!(error.what.contains(why) && error.next.is_some(), "{error}");
        assert_eq!(sim.read("data/blance.db"), "tuesday");
    }
    now(&sim.ctl()).unwrap();
    let file = here(&sim.ctl()).unwrap().remove(0).path.display().to_string();
    assert!(restore(&sim.ctl(), &Wish { file, ..at("2026-01-01 00:00") }).is_err());
    let text = crate::time::shown(before);
    restore(&sim.ctl(), &at(text.trim_end_matches(" WIB"))).unwrap();
    assert_eq!(sim.read("data/blance.db"), "monday cleaned for budi");
    is_whole(&sim);
}

#[test]
fn without_the_four_lines_there_is_nothing_to_bring_back() {
    let sim = crate::deploy::perform_tests::after(&[1]);
    assert!(restore(&sim.ctl(), &back(&sim)).unwrap_err().what.contains("There is no continuous copy"));
}

/// Killed or failing at any operation: the copy of the lost machine is never below an empty database, and afterwards the
/// copy runs for exactly the database that was chosen.
#[test]
fn a_new_machine_ends_with_one_database_and_a_copy_that_fits_whatever_happens() {
    let lost = shop();
    for fuse in FUSES {
        let mut n = 1;
        loop {
            let sim = started(&lost);
            sim.with(fuse(n), |ctl| restore(ctl, &back(&sim)));
            let done = sim.count.get() < n;
            up(&sim.ctl()).unwrap_or_else(|error| panic!("operation {n}: {error}"));
            at_rest(&sim);
            let database = sim.read("data/blance.db");
            assert!(
                sim.newest("live").unwrap().starts_with("tuesday"),
                "operation {n}: {:?}",
                sim.world.borrow().buckets
            );
            if database == "empty" {
                assert!(!done && !sim.copying(), "operation {n}");
                // The way is still open.
                restore(&sim.ctl(), &back(&sim)).unwrap_or_else(|error| panic!("operation {n}: {error}"));
            }
            assert!(sim.read("data/blance.db").starts_with("tuesday cleaned"), "operation {n}");
            is_whole(&sim);
            if done {
                assert!(n > 25);
                break;
            }
            n += 1;
        }
    }
}

/// The same on a machine whose copy runs, also one that an older version of this program set up.
#[test]
fn a_restore_on_the_same_machine_never_stops_the_copy() {
    for old_version in [false, true] {
        for fuse in FUSES {
            let mut n = 1;
            loop {
                let sim = shop();
                if old_version {
                    std::fs::remove_file(sim.path("litestream/buckets")).unwrap();
                }
                sim.with(fuse(n), |ctl| restore(ctl, &back(&sim)));
                let done = sim.count.get() < n;
                up(&sim.ctl()).unwrap_or_else(|error| panic!("operation {n}: {error}"));
                at_rest(&sim);
                is_whole(&sim);
                if done {
                    break;
                }
                n += 1;
            }
        }
    }
}

/// A first deploy, killed or failing at any operation and then repeated. `None`: the bucket is empty.
fn first_deploys(lost: Option<&Sim>) {
    for fuse in FUSES {
        let mut n = 1;
        loop {
            let sim = lost.map_or_else(|| bare("live"), next_machine);
            // Before the first deploy has ended there are no customers who could be left alone.
            maintenance(&sim.ctl(), true).unwrap();
            sim.with(fuse(n), |ctl| deploy(ctl, order(1)));
            let done = sim.count.get() < n;
            if up(&sim.ctl()).is_err() {
                deploy(&sim.ctl(), order(1)).unwrap_or_else(|error| panic!("operation {n}: {error}"));
            }
            maintenance(&sim.ctl(), false).unwrap();
            at_rest(&sim);
            if let Some(lost) = lost {
                assert!(!sim.copying(), "operation {n}");
                assert_eq!(sim.world.borrow().buckets, lost.world.borrow().buckets, "operation {n}");
            } else {
                is_whole(&sim);
            }
            if done {
                break;
            }
            n += 1;
        }
    }
}

#[test]
fn an_interrupted_first_deploy_overwrites_no_copy() {
    first_deploys(Some(&shop()));
}

#[test]
fn an_interrupted_first_deploy_still_begins_the_copy_in_an_empty_bucket() {
    first_deploys(None);
}

#[test]
fn every_day_goes_on_as_before() {
    for old_version in [false, true] {
        let sim = shop();
        if old_version {
            std::fs::remove_file(sim.path("litestream/buckets")).unwrap();
        }
        // The bucket need not answer: it is known whose copy it holds.
        sim.world.borrow_mut().bucket_down = true;
        deploy(&sim.ctl(), order(2)).unwrap();
        is_whole(&sim);
        deploy(&sim.ctl(), again(&sim, false)).unwrap();
        deploy(&sim.ctl(), again(&sim, true)).unwrap();
        is_whole(&sim);
        rollback(&sim.ctl(), Some(&digest(1)), 300).unwrap();
        is_whole(&sim);
        down(&sim.ctl()).unwrap();
        up(&sim.ctl()).unwrap();
        is_whole(&sim);
        assert!(!sim.say.text().contains("ATTENTION"));
    }
}

/// The database was deleted here: the next server makes an empty one.
#[test]
fn an_empty_database_on_the_same_machine_is_a_new_one() {
    let sim = shop();
    std::fs::remove_file(sim.path("data/blance.db")).unwrap();
    up(&sim.ctl()).unwrap();
    assert!(!sim.copying());
    assert_eq!(sim.newest("live").unwrap(), "tuesday");
    restore(&sim.ctl(), &back(&sim)).unwrap();
    is_whole(&sim);
}

#[test]
fn another_bucket_is_asked_first() {
    let sim = shop();
    sim.world.borrow_mut().buckets.insert("other".to_owned(), vec![(sim.clock.now(), "x".to_owned())]);
    copy_to(&sim, "other");
    deploy(&sim.ctl(), again(&sim, true)).unwrap();
    assert!(!sim.copying());
    assert_eq!(sim.newest("other").unwrap(), "x");
    // On purpose. What it remembers about the first bucket must not go into this one.
    restart(&sim.ctl(), "litestream", true).unwrap();
    assert_eq!(sim.newest("other").unwrap(), "tuesday");
    // Back to the first one, which knows nothing of what happened meanwhile.
    write(&sim, "wednesday");
    copy_to(&sim, "live");
    up(&sim.ctl()).unwrap();
    is_whole(&sim);
}

/// The owner makes a new bucket and writes its name into `.env`. Every command that comes next either moves the copy there,
/// whole, or says that it still goes to the old one.
#[test]
fn a_new_bucket_gets_a_whole_copy() {
    type Way = fn(&Sim);
    let ways: [(Way, bool); 4] = [
        (|sim| up(&sim.ctl()).unwrap(), true),
        (|sim| restart(&sim.ctl(), "litestream", false).unwrap(), true),
        (|sim| deploy(&sim.ctl(), again(sim, true)).unwrap(), true),
        (|sim| deploy(&sim.ctl(), again(sim, false)).unwrap(), false),
    ];
    for (way, moves) in ways {
        let sim = shop();
        copy_to(&sim, "fresh");
        crate::watch::once(&sim.ctl()).unwrap();
        assert!(sim.say.text().contains("still goes to the bucket of before"), "{}", sim.say.text());
        way(&sim);
        assert_eq!(sim.newest("fresh").as_deref(), moves.then_some("tuesday"), "{}", sim.say.text());
        assert_eq!(sim.say.text().ends_with("Next: blancectl up"), !moves, "{}", sim.say.text());
        up(&sim.ctl()).unwrap();
        write(&sim, "wednesday");
        assert_eq!(sim.newest("fresh").unwrap(), "wednesday");
        assert_eq!(sim.newest("live").unwrap(), "tuesday");
    }
}

/// Killed or failing at any point of the change: `up` ends with a whole copy in the new bucket.
#[test]
fn a_change_of_the_bucket_can_be_interrupted() {
    for fuse in FUSES {
        let mut n = 1;
        loop {
            let sim = shop();
            copy_to(&sim, "fresh");
            let _ = sim.with(fuse(n), up);
            let ended = sim.count.get() < n;
            up(&sim.ctl()).unwrap_or_else(|error| panic!("operation {n}: {error}"));
            write(&sim, "wednesday");
            assert_eq!(sim.newest("fresh").unwrap(), "wednesday", "operation {n}");
            if ended {
                break;
            }
            n += 1;
        }
        assert!(n > 8, "only {n} operations");
    }
}

/// The copy stood still for days, and nobody read the alarms. Whoever brings it back hears of it before the question.
#[test]
fn an_old_state_is_named_before_the_question() {
    let lost = shop();
    let sim = next_machine(&lost);
    sim.clock.advance(Duration::from_hours(5 * 24));
    deploy(&sim.ctl(), order(1)).unwrap();
    restore(&sim.ctl(), &back(&sim)).unwrap();
    let text = sim.say.text();
    let (before, _) = text.split_once("What happens now").unwrap();
    assert!(before.contains("Its newest state is from") && before.contains("A nightly copy may be newer"), "{text}");
}

/// Everything is stopped, to end a damage. The networks are gone too, and no container can fetch anything.
#[test]
fn a_restore_after_down_says_what_comes_first() {
    let sim = shop();
    down(&sim.ctl()).unwrap();
    let error = restore(&sim.ctl(), &back(&sim)).unwrap_err();
    assert!(
        error.to_string().contains("Everything is stopped") && error.to_string().contains("blancectl up"),
        "{error}"
    );
}

#[test]
fn a_bucket_that_does_not_answer_is_not_taken_for_an_empty_one() {
    let lost = shop();
    let sim = next_machine(&lost);
    sim.world.borrow_mut().bucket_down = true;
    deploy(&sim.ctl(), order(1)).unwrap();
    assert!(!sim.copying());
    assert!(sim.say.text().contains("not known whose copy the bucket holds"), "{}", sim.say.text());
    list(&sim.ctl()).unwrap();
    sim.world.borrow_mut().bucket_down = false;
    up(&sim.ctl()).unwrap();
    assert!(!sim.copying());
    assert_eq!(sim.world.borrow().buckets, lost.world.borrow().buckets);
}

/// Somebody writes the four lines on a machine that has run for a while.
#[test]
fn a_copy_that_was_switched_on_later_says_how_it_begins() {
    let sim = crate::deploy::perform_tests::after(&[1]);
    copy_to(&sim, "live");
    deploy(&sim.ctl(), again(&sim, false)).unwrap();
    assert!(sim.say.text().ends_with("ATTENTION: The continuous copy does not run.\n  Next: blancectl up"));
    up(&sim.ctl()).unwrap();
    is_whole(&sim);
}
