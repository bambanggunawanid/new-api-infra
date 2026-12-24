//! Which problems are told, and when. A pure function, so that "never twice within 4 hours" can be tested.

use std::collections::BTreeMap;
use std::time::Duration;

use blance_common::Ms;
use serde::{Deserialize, Serialize};

/// The same problem is not told again before this.
const REPEAT: Duration = Duration::from_hours(4);
/// How often something that waits for the owner is repeated.
const SLOW_REPEAT: Duration = Duration::from_hours(24);

/// Something that is wrong now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alarm {
    /// Names the problem over time: `core`, `disk`, `restarts:edge-proxy`.
    pub key: String,
    pub text: String,
    /// Checks in a row before it is told. 1: at once.
    pub patience: u32,
    /// Once a day is enough.
    pub slow: bool,
}

impl Alarm {
    pub fn new(key: impl Into<String>, text: impl Into<String>) -> Self {
        Self { key: key.into(), text: text.into(), patience: 1, slow: false }
    }

    #[must_use]
    pub const fn after(mut self, checks: u32) -> Self {
        self.patience = checks;
        self
    }

    #[must_use]
    pub const fn daily(mut self) -> Self {
        self.slow = true;
        self
    }
}

/// What is remembered about one problem.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    pub since: Option<Ms>,
    /// Checks in a row that found it.
    pub count: u32,
    pub told: Option<Ms>,
    /// It was told, and the end of it was not told yet.
    pub open: bool,
    pub text: String,
}

pub type Memory = BTreeMap<String, Seen>;

/// One message for everything that has to be said now, or `None`. The memory that comes back is saved only after the
/// message has gone out; else it is tried again a minute later.
pub fn decide(memory: &Memory, alarms: &[Alarm], now: Ms) -> (Memory, Option<String>) {
    let mut memory = memory.clone();
    let mut fresh = Vec::new();
    let mut still = Vec::new();
    let mut over = Vec::new();
    for alarm in alarms {
        let seen = memory.entry(alarm.key.clone()).or_default();
        seen.count = seen.count.saturating_add(1);
        seen.since.get_or_insert(now);
        seen.text.clone_from(&alarm.text);
        if seen.count < alarm.patience {
            continue;
        }
        let pause = if alarm.slow { SLOW_REPEAT } else { REPEAT };
        if seen.told.is_none_or(|told| now.since(told) >= pause) {
            let age = seen.since.map_or(Duration::ZERO, |since| now.since(since));
            if seen.open {
                still.push(format!("{} (for {})", alarm.text, crate::time::long(age)));
            } else {
                fresh.push(alarm.text.clone());
            }
            seen.told = Some(now);
            seen.open = true;
        }
    }
    memory.retain(|key, seen| {
        if alarms.iter().any(|a| a.key == *key) {
            return true;
        }
        if seen.open {
            over.push(seen.text.clone());
        }
        // The time of the last message stays, so a problem that comes and goes is not told every minute.
        *seen = Seen { told: seen.told, ..Seen::default() };
        seen.told.is_some_and(|told| now.since(told) < SLOW_REPEAT)
    });
    let part = |head: &str, lines: &[String]| {
        if lines.is_empty() {
            String::new()
        } else {
            format!("{head}\n{}\n", lines.iter().map(|l| format!("- {l}\n")).collect::<String>())
        }
    };
    let message = [part("Needs attention:", &fresh), part("Still open:", &still), part("Over:", &over)].concat();
    (memory, (!message.is_empty()).then(|| message.trim_end().to_owned()))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const START: Ms = Ms::new(1_798_009_200_000);

    fn minute(n: u64) -> Ms {
        START.plus(Duration::from_mins(n))
    }

    #[test]
    fn several_problems_make_one_message_and_it_is_not_repeated() {
        let alarms = [Alarm::new("disk", "The disk is 91 % full."), Alarm::new("backup", "No backup for 27 hours.")];
        let (memory, message) = decide(&Memory::new(), &alarms, minute(0));
        assert_eq!(message.unwrap(), "Needs attention:\n- The disk is 91 % full.\n- No backup for 27 hours.");
        let (memory, message) = decide(&memory, &alarms, minute(1));
        assert_eq!(message, None);
        let (memory, message) = decide(&memory, &alarms, minute(239));
        assert_eq!(message, None);
        let (memory, message) = decide(&memory, &alarms[..1], minute(240));
        assert_eq!(
            message.unwrap(),
            "Still open:\n- The disk is 91 % full. (for 4 hours)\n\nOver:\n- No backup for 27 hours."
        );
        let (_, message) = decide(&memory, &[], minute(241));
        assert_eq!(message.unwrap(), "Over:\n- The disk is 91 % full.");
    }

    #[test]
    fn a_short_trouble_is_not_told() {
        let core = [Alarm::new("core", "The server does not answer.").after(3)];
        let (memory, message) = decide(&Memory::new(), &core, minute(0));
        assert_eq!(message, None);
        let (memory, message) = decide(&memory, &core, minute(1));
        assert_eq!(message, None);
        let (gone, message) = decide(&memory, &[], minute(2));
        assert_eq!((message, gone.len()), (None, 0));
        let (_, message) = decide(&memory, &core, minute(2));
        assert!(message.is_some());
    }

    proptest! {
        /// Whatever comes and goes: one problem is announced at most once in 4 hours.
        #[test]
        fn never_twice_within_four_hours(there in prop::collection::vec(any::<bool>(), 1..600), patience in 1_u32..4) {
            let mut memory = Memory::new();
            let mut told: Option<u64> = None;
            for (at, here) in (0_u64..).zip(there) {
                let alarms = if here { vec![Alarm::new("x", "It is broken.").after(patience)] } else { Vec::new() };
                let (next, message) = decide(&memory, &alarms, minute(at));
                memory = next;
                let message = message.unwrap_or_default();
                if message.contains("Needs attention") || message.contains("Still open") {
                    if let Some(before) = told {
                        prop_assert!(at - before >= 240, "{before} and {at}");
                    }
                    told = Some(at);
                }
            }
        }
    }
}
