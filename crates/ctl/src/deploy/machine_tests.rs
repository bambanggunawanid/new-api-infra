//! Every order of events, every failure and every moment of being killed, against a small model of the machine.

use std::collections::{HashSet, VecDeque};
use std::hash::{Hash as _, Hasher as _};

use blance_common::Ms;
use proptest::prelude::*;

use super::machine::*;
use crate::layout::Slot;
use crate::release::tests::release;
use crate::state::State;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Server {
    Absent,
    Up,
    /// Finishes its requests; may end at any time.
    Stopping,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct World {
    blue: Server,
    green: Server,
    /// Where nginx sends customers.
    route: Option<Slot>,
}

const EMPTY: World = World { blue: Server::Absent, green: Server::Absent, route: None };

/// What happens to one action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Luck {
    Works,
    /// Fails and leaves nothing behind.
    Fails,
    /// Fails after a part of it was done, where that is possible.
    FailsHalfway,
    /// The program is killed before the action …
    KilledBefore,
    /// … or after it, before the result was saved.
    KilledAfter,
}

const ALL: [Luck; 5] = [Luck::Works, Luck::Fails, Luck::FailsHalfway, Luck::KilledBefore, Luck::KilledAfter];

impl World {
    fn slot(&mut self, slot: Slot) -> &mut Server {
        match slot {
            Slot::Blue => &mut self.blue,
            Slot::Green => &mut self.green,
        }
    }

    /// Customers must always reach a running server once there was one. `first`: nobody was live before this deploy.
    fn check(&mut self, first: bool, during: &str) {
        if let Some(slot) = self.route {
            let server = *self.slot(slot);
            assert!(server == Server::Up || first, "{during}: customers are sent to {slot:?}, which is {server:?}");
        }
    }

    fn act(&mut self, action: &Action, whole: bool, half: bool) {
        match action {
            Action::Free(slot) | Action::Remove(slot) if whole => *self.slot(*slot) = Server::Absent,
            Action::Start(slot) => {
                assert_eq!(*self.slot(*slot), Server::Absent, "a slot is started only when it is free");
                if whole || half {
                    *self.slot(*slot) = Server::Up;
                }
            }
            Action::Route(slot) => {
                assert_eq!(*self.slot(*slot), Server::Up, "customers are sent only to a running server");
                if whole {
                    self.route = Some(*slot);
                }
            }
            _ => {}
        }
    }
}

const NOW: Ms = Ms::new(1_000_000);

/// Applies what the machine decided and gives back the event for the next round.
fn perform(world: &mut World, next: &Next, luck: Luck) -> Event {
    let first = next.state.live.is_none();
    if let Some(slot) = next.stop {
        assert_ne!(world.route, Some(slot), "the server that has the customers is told to stop");
        *world.slot(slot) = Server::Stopping;
    }
    world.check(first, "after stopping");
    let Some(action) = &next.action else { return Event::Resumed };
    if luck != Luck::KilledBefore {
        world.act(action, matches!(luck, Luck::Works | Luck::KilledAfter), luck == Luck::FailsHalfway);
    }
    world.check(first, &format!("{action:?} {luck:?}"));
    match luck {
        Luck::Works => match (action, &next.state.run) {
            (Action::Verify, Some(run)) => {
                let number = u64::from_str_radix(&run.release.digest[7..], 16).unwrap();
                Event::Checked(release(number))
            }
            _ => Event::Did,
        },
        Luck::Fails | Luck::FailsHalfway => Event::Failed("it broke.".to_owned()),
        Luck::KilledBefore | Luck::KilledAfter => Event::Resumed,
    }
}

/// When a deploy has ended, the notes and the world agree.
fn agree(state: &State, world: World) {
    // Before the first deploy has worked there is no customer to lose, whatever nginx points at.
    if let (None, Some(slot)) = (&state.run, state.live) {
        assert_eq!(world.route, Some(slot), "{state:?}\n{world:?}");
        assert!(state.slot(slot).is_some());
        assert_ne!(state.draining.map(|d| d.slot), Some(slot));
    }
}

fn order(kind: Kind, number: u64) -> Event {
    Event::Asked(Order { kind, release: release(number), infra: false, accept_faults: false, watch_seconds: 300 })
}

#[test]
fn every_path_keeps_one_live_server_and_ends() {
    // Every state that can be reached with three releases, every result of every action.
    let begin = Next { state: State::default(), action: None, stop: None };
    let key = |next: &Next, world: &World| {
        let mut hash = std::hash::DefaultHasher::new();
        format!("{next:?}{world:?}").hash(&mut hash);
        hash.finish()
    };
    let mut seen = HashSet::from([key(&begin, &EMPTY)]);
    let mut open = VecDeque::from([(begin, EMPTY)]);
    while let Some((step, world)) = open.pop_front() {
        let mut results = Vec::new();
        if step.action.is_some() || step.stop.is_some() || step.state.run.is_some() {
            for luck in ALL {
                let mut world = world;
                let event = perform(&mut world, &step, luck);
                results.push((event, world));
            }
        } else {
            agree(&step.state, world);
        }
        if step.state.run.is_none() {
            // The last action of a deploy is only to stop a server; `perform` has just done it.
            let mut world = results.pop().map_or(world, |(_, world)| world);
            results = [1, 2, 3].map(|number| (order(Kind::Deploy, number), world)).to_vec();
            if let Some(live) = step.state.live_release() {
                results.push((order(Kind::Same, live.sequence), world));
            }
            if let Some(previous) = step.state.previous() {
                results.push((order(Kind::Rollback, previous.sequence), world));
            }
            // A server that was told to stop may be gone before the next deploy, or not.
            for slot in [Slot::Blue, Slot::Green] {
                if *world.slot(slot) == Server::Stopping {
                    *world.slot(slot) = Server::Absent;
                    results.push((order(Kind::Deploy, 3), world));
                }
            }
        }
        for (event, world) in results {
            if let Ok(mut step) = next(&step.state, event, NOW) {
                // Texts decide nothing; without them equal states are seen as equal.
                step.state.last = None;
                if let Some(run) = &mut step.state.run {
                    run.why = run.why.take().map(|_| String::new());
                }
                if seen.insert(key(&step, &world)) {
                    open.push_back((step, world));
                }
            }
        }
    }
    assert!(seen.len() > 1000, "only {} states were reached", seen.len());
}

fn lucks() -> impl Strategy<Value = Vec<Luck>> {
    prop::collection::vec(prop::sample::select(ALL.to_vec()), 0..60)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4000))]

    /// Several deploys one after the other with any mixture of failures. Then the luck returns, and it must come to rest.
    #[test]
    fn any_mixture_of_failures_ends_with_a_live_server(orders in prop::collection::vec((0_u64..6, 1_u64..5), 1..5), lucks in lucks()) {
        let mut state = State::default();
        let mut world = EMPTY;
        let mut lucks = lucks.into_iter();
        for (kind, number) in orders {
            let kind = match kind { 0 => Kind::Same, 1 => Kind::Rollback, _ => Kind::Deploy };
            let number = if kind == Kind::Same { state.live_release().map_or(number, |r| r.sequence) } else { number };
            let was_live = state.live;
            let mut event = order(kind, number);
            for round in 0..400 {
                let next = match next(&state, event, NOW) {
                    Ok(next) => next,
                    Err(_) => break,
                };
                state = next.state.clone();
                event = perform(&mut world, &next, lucks.next().unwrap_or(Luck::Works));
                if state.run.is_none() { break; }
                prop_assert!(round < 399, "it does not come to rest: {state:?}");
            }
            agree(&state, world);
            prop_assert!(was_live.is_none() || state.live.is_some(), "a live server was lost");
        }
    }
}

fn state_after(numbers: &[u64]) -> (State, World) {
    let (mut state, mut world) = (State::default(), EMPTY);
    for number in numbers {
        let mut step = next(&state, order(Kind::Deploy, *number), NOW).unwrap();
        while step.state.run.is_some() {
            let event = perform(&mut world, &step, Luck::Works);
            step = next(&step.state, event, NOW).unwrap();
        }
        perform(&mut world, &step, Luck::Works);
        state = step.state;
    }
    (state, world)
}

#[test]
fn a_good_deploy_takes_every_step_once() {
    let (state, _) = state_after(&[1]);
    assert_eq!(state.live, Some(Slot::Blue));
    let mut step = next(&state, order(Kind::Deploy, 2), NOW).unwrap();
    let mut actions = Vec::new();
    while let Some(action) = &step.action {
        actions.push(action.clone());
        let event = if *action == Action::Verify { Event::Checked(release(2)) } else { Event::Did };
        step = next(&step.state, event, NOW).unwrap();
    }
    let green = Slot::Green;
    assert_eq!(
        actions,
        [
            Action::Verify,
            Action::Pull,
            Action::Check,
            Action::Backup,
            Action::Free(green),
            Action::Start(green),
            Action::Smoke(green),
            Action::Route(green),
            Action::Jobs(green),
            Action::Watch { slot: green, until: Ms::new(1_300_000) },
        ]
    );
    assert_eq!((step.state.live, step.stop), (Some(green), Some(Slot::Blue)));
    assert_eq!(step.state.last.unwrap().text, "release 2 (000000000000) is live.");
}

#[test]
fn a_bad_release_in_the_watch_goes_back_and_says_why() {
    let (state, _) = state_after(&[1]);
    let run = Run {
        kind: Kind::Deploy,
        step: Step::Watch,
        to: Slot::Green,
        from: Some(Slot::Blue),
        release: release(2),
        infra: false,
        accept_faults: false,
        watch_seconds: 300,
        started: NOW,
        since: NOW,
        why: None,
        tries: 0,
        before: None,
    };
    let state = State { run: Some(run), live: Some(Slot::Green), green: Some(release(2)), ..state };
    let step = next(&state, Event::Failed("8 of 40 answers were errors.".to_owned()), NOW).unwrap();
    assert_eq!(step.action, Some(Action::Route(Slot::Blue)));
    let step = next(&step.state, Event::Did, NOW).unwrap();
    assert_eq!((step.state.live, step.action), (Some(Slot::Blue), Some(Action::Jobs(Slot::Blue))));
    let step = next(&step.state, Event::Did, NOW).unwrap();
    assert_eq!((step.stop, step.action), (Some(Slot::Green), None));
    let last = step.state.last.unwrap();
    assert!(!last.ok);
    assert_eq!(last.text, "8 of 40 answers were errors.\nCustomers are back on release 1 (000000000000).");
    assert_eq!(step.state.highest, 1, "a release that failed may come again");
}

#[test]
fn going_back_needs_no_backup_of_a_broken_server() {
    let (state, _) = state_after(&[1, 2]);
    let step = next(&state, order(Kind::Rollback, 1), NOW).unwrap();
    let step = next(&step.state, Event::Checked(release(1)), NOW).unwrap();
    let step = next(&step.state, Event::Did, NOW).unwrap();
    let step = next(&step.state, Event::Did, NOW).unwrap();
    assert_eq!(step.action, Some(Action::Free(Slot::Blue)));
}

#[test]
fn an_older_release_is_refused_unless_it_was_live_here() {
    let (state, _) = state_after(&[5, 9]);
    let ask = |number| {
        let step = next(&state, order(Kind::Deploy, number), NOW).unwrap();
        next(&step.state, Event::Checked(release(number)), NOW).unwrap()
    };
    let refused = ask(7);
    assert_eq!(refused.action, None);
    assert!(refused.state.last.unwrap().text.contains("older than release 9"));
    assert_eq!(ask(5).action, Some(Action::Pull));
    assert_eq!(ask(10).action, Some(Action::Pull));
}

#[test]
fn a_second_order_is_refused_and_changes_nothing() {
    let (state, _) = state_after(&[1]);
    let step = next(&state, order(Kind::Deploy, 2), NOW).unwrap();
    let error = next(&step.state, order(Kind::Deploy, 3), NOW).unwrap_err();
    assert!(error.what.contains("has not ended: it was checking the release"), "{error}");
    let error = next(&state, order(Kind::Deploy, 1), NOW).unwrap_err();
    assert!(error.what.contains("already live"), "{error}");
}

#[test]
fn a_signed_file_about_another_image_is_refused() {
    let step = next(&State::default(), order(Kind::Deploy, 2), NOW).unwrap();
    let step = next(&step.state, Event::Checked(release(3)), NOW).unwrap();
    assert_eq!(step.action, None);
    assert!(!step.state.last.unwrap().ok);
}

#[test]
fn an_interrupted_deploy_goes_live_only_when_the_switch_had_begun() {
    let (state, _) = state_after(&[1]);
    let at = |step: Step| {
        let run = Run {
            kind: Kind::Deploy,
            step,
            to: Slot::Green,
            from: Some(Slot::Blue),
            release: release(2),
            infra: false,
            accept_faults: false,
            watch_seconds: 300,
            started: NOW,
            since: NOW,
            why: None,
            tries: 0,
            before: None,
        };
        let state = State { run: Some(run), ..state.clone() };
        next(&state, Event::Resumed, NOW.plus(std::time::Duration::from_secs(100))).unwrap().action
    };
    assert_eq!(at(Step::Pull), None);
    assert_eq!(at(Step::Start), Some(Action::Remove(Slot::Green)));
    assert_eq!(at(Step::Smoke), Some(Action::Remove(Slot::Green)));
    assert_eq!(at(Step::Switch), Some(Action::Route(Slot::Green)));
    assert_eq!(at(Step::Back), Some(Action::Route(Slot::Blue)));
    // The five minutes are not started again.
    assert_eq!(at(Step::Watch), Some(Action::Watch { slot: Slot::Green, until: Ms::new(1_300_000) }));
}

/// Customers may have been with the new server since the first try, so its requests count from there.
#[test]
fn a_switch_that_is_repeated_keeps_its_time() {
    let (state, mut world) = state_after(&[1]);
    let mut step = next(&state, order(Kind::Deploy, 2), NOW).unwrap();
    while !matches!(step.action, Some(Action::Route(_))) {
        assert_eq!(step.state.since.slot(Slot::Green), None);
        let event = perform(&mut world, &step, Luck::Works);
        step = next(&step.state, event, NOW).unwrap();
    }
    let later = NOW.plus(std::time::Duration::from_secs(90));
    let step = next(&step.state, Event::Resumed, later).unwrap();
    assert_eq!(step.action, Some(Action::Route(Slot::Green)));
    assert_eq!(step.state.since.slot(Slot::Green), Some(NOW));
    // The old server keeps its own time when customers come back to it.
    let step = next(&step.state, Event::Failed("nginx.".to_owned()), later).unwrap();
    assert_eq!((step.action, step.state.since.slot(Slot::Blue)), (Some(Action::Route(Slot::Blue)), Some(NOW)));
}

#[test]
fn only_the_first_release_of_a_machine_is_watched_shortly() {
    let watched = |state: &State, number| {
        let next = next(state, order(Kind::Deploy, number), NOW).unwrap();
        next.state.run.unwrap().watch_seconds
    };
    assert_eq!(watched(&State::default(), 1), 20);
    assert_eq!(watched(&state_after(&[1]).0, 2), 300);
}
