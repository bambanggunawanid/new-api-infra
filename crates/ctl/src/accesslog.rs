//! The access log of the public door: one JSON object per line, one file per day.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use blance_common::Ms;
use serde::{Deserialize, Serialize};

use crate::files::Files;
use crate::layout::Layout;
use crate::trouble::Result;

/// How much of the newest files is read. At 400 bytes a line that is about 40.000 requests.
const MOST: u64 = 16 * 1024 * 1024;

/// How many parts of the service are judged one by one, the busiest first. More are only addresses that nobody has.
const PARTS: usize = 100;
/// Somebody who goes after so many seconds without a word has not changed their mind: they gave up.
const LONG: f32 = 30.0;
/// So often a client library tries by itself before it tells its program that a call has failed.
const TRIES: u64 = 3;
/// Fewer failed calls say nothing: the best server has one or two now and then.
const ENOUGH: u64 = 3;
/// Fewer than `ENOUGH` failed calls of the old server are weighed as if at least so many people had come. A bad moment at
/// night excuses nobody.
const FEW: u64 = 20;
/// So many people are needed before it counts that nobody's key is right any more. A thief who tries keys is one or two.
const PEOPLE: u64 = 10;

/// What the checks need of one request.
#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Line {
    t: String,
    /// The customer's address.
    #[serde(default)]
    ip: String,
    #[serde(default)]
    path: String,
    /// Status that the customer got.
    #[serde(default)]
    st: u16,
    /// Seconds from the first byte of the question to the last one of the answer.
    #[serde(default)]
    dur: f32,
    /// Status that the server gave to nginx. nginx replaces some of them for the customer.
    #[serde(default)]
    ust: String,
    #[serde(default)]
    up: String,
}

/// Requests that reached a server, and how they ended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rate {
    pub requests: u64,
    /// An error of ours: 500, 502, 504. A model maker that fails is never one of these.
    pub errors: u64,
    /// The server turned them away: paused, busy, or the maker of the model does not answer.
    pub busy: u64,
    /// The customer went away after a long time without a word from the server.
    pub left: u64,
    /// The server says that the customer is wrong: no such key, no credit, no such address. That says nothing about the
    /// server, and one scanner makes hundreds of them, so they count neither for it nor against it.
    pub refused: u64,
    /// How many calls the failed requests were.
    pub calls: Calls,
}

/// Failed calls: the requests of one address within one minute, three by three. See `TRIES`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Calls {
    pub errors: u64,
    pub busy: u64,
    pub left: u64,
}

impl Rate {
    /// Those that say something about the server.
    pub const fn asked(self) -> u64 {
        self.requests.saturating_sub(self.refused)
    }

    /// At least three calls that are more than 2 % of at least 20 requests, or at night, when few people come, half of all.
    pub const fn is_bad(self) -> bool {
        self.calls.errors >= ENOUGH
            && ((self.asked() >= 20 && self.errors * 50 > self.asked()) || self.errors * 2 >= self.asked())
    }

    /// Half of all customers or more were turned away.
    pub const fn is_closed(self) -> bool {
        self.calls.busy >= ENOUGH && self.busy * 2 >= self.asked()
    }

    /// Half of all customers or more waited in vain.
    pub const fn is_silent(self) -> bool {
        self.calls.left >= ENOUGH && self.left * 2 >= self.asked()
    }

    /// Whether errors are more than three times as frequent as in `before`, or 40 more of 100.
    pub const fn is_worse_than(self, before: Self) -> bool {
        let then = before.share(before.errors, before.calls.errors);
        self.errors * then.1 > 3 * then.0 * self.asked() || self.grew(self.errors, then)
    }

    /// Whether the share that is turned away is higher by at least 40 of 100 than the share that got no answer from the old
    /// server for whatever reason. For the customer a paused model is not worse than an error.
    pub const fn is_more_closed_than(self, before: Self) -> bool {
        self.grew(self.busy, before.in_vain())
    }

    pub const fn is_more_silent_than(self, before: Self) -> bool {
        self.grew(self.left, before.in_vain())
    }

    const fn in_vain(self) -> (u64, u64) {
        let Calls { errors, busy, left } = self.calls;
        self.share(self.errors + self.busy + self.left, errors + busy + left)
    }

    /// `failed` of how many, as the old server's part in a comparison.
    const fn share(self, failed: u64, calls: u64) -> (u64, u64) {
        (failed, if calls < ENOUGH && self.asked() < FEW { FEW } else { self.asked() })
    }

    const fn grew(self, now: u64, (then, of): (u64, u64)) -> bool {
        let asked = self.asked();
        asked > 0 && 10 * now * of >= 10 * then * asked + 4 * asked * of
    }

    /// `to`: which requests these are, for the text.
    fn trouble(self, before: Self, to: &str) -> Option<Bad> {
        let (Self { errors, busy, left, .. }, asked) = (self, self.asked());
        let bad = |why, text| Some(Bad { why, text });
        if self.is_bad() && self.is_worse_than(before) {
            bad(Why::Errors, format!("{errors} of {asked} requests{to} ended in an error of the new server."))
        } else if self.is_closed() && self.is_more_closed_than(before) {
            bad(Why::Busy, format!("The new server turned {busy} of {asked} requests{to} away."))
        } else if self.is_silent() && self.is_more_silent_than(before) {
            bad(Why::Silent, format!("{left} of {asked} requests{to} got no answer from the new server."))
        } else {
            None
        }
    }
}

/// People who come with a key, one for each address.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct People {
    /// At least one request was answered.
    pub served: u64,
    /// Every key was wrong.
    pub refused: u64,
}

impl People {
    /// Whether nine of ten keys are wrong now, and at least half were right before.
    fn trouble(self, before: Self) -> Option<Bad> {
        let Self { served, refused } = self;
        let all = served + refused;
        (refused >= PEOPLE && refused * 10 >= all * 9 && before.served >= PEOPLE && before.served >= before.refused)
            .then(|| Bad {
                why: Why::Refused,
                text: format!(
                    "The new server refused the keys of {refused} of {all} customers. The one before took them."
                ),
            })
    }
}

/// Why a server is not good enough.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bad {
    pub why: Why,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// Always the fault of the server.
    Errors,
    /// Can also come from outside, when a model maker is down, or from an operator who stopped something.
    Busy,
    Silent,
    Refused,
}

/// The requests of a server, all together and by part of the service: a format that few people use can fail completely and
/// be lost among the others.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rates {
    pub all: Rate,
    pub parts: BTreeMap<String, Rate>,
    pub people: People,
}

impl Rates {
    /// Only what can be compared with later: `state.json` is read by people.
    #[must_use]
    pub fn short(self) -> Self {
        let mut parts: Vec<_> = self.parts.into_iter().filter(|(_, rate)| rate.asked() >= 3).collect();
        parts.sort_by_key(|(_, rate)| std::cmp::Reverse(rate.requests));
        parts.truncate(PARTS);
        Self { parts: parts.into_iter().collect(), ..self }
    }

    /// For a time when customers were turned away for a reason that is not the server.
    #[must_use]
    pub fn without_busy(mut self) -> Self {
        for rate in self.parts.values_mut().chain([&mut self.all]) {
            rate.requests -= rate.busy;
            (rate.busy, rate.calls.busy) = (0, 0);
        }
        self
    }

    /// For a time when the model makers do not answer.
    #[must_use]
    pub fn only_errors(self) -> Self {
        let mut rates = self.without_busy();
        for rate in rates.parts.values_mut().chain([&mut rates.all]) {
            rate.requests -= rate.left;
            (rate.left, rate.calls.left) = (0, 0);
        }
        rates
    }

    /// Why this server is not good enough, compared with the one `before`.
    pub fn trouble(&self, before: &Self) -> Option<Bad> {
        let parts = || {
            self.parts.iter().find_map(|(part, now)| {
                let known = before.parts.get(part).copied();
                // An error is one wherever it comes from. That a part is closed can be right, and only somebody who asked
                // the old server for it knows whether it was open.
                let now = if known.is_some() {
                    *now
                } else {
                    Rate { busy: 0, left: 0, calls: Calls { busy: 0, left: 0, ..now.calls }, ..*now }
                };
                now.trouble(known.unwrap_or_default(), &format!(" to {part}"))
            })
        };
        self.all.trouble(before.all, "").or_else(parts).or_else(|| self.people.trouble(before.people))
    }
}

/// `/v1/chat` of `/v1/chat/completions`, `/api/v1/keys` of `/api/v1/keys/7`.
fn part(path: &str) -> String {
    let words = if path.starts_with("/api/") { 3 } else { 2 };
    path.split('/').skip(1).take(words).fold(String::new(), |all, word| all + "/" + word)
}

/// Counts the requests between two moments. With `address`: only those that went to this server.
pub fn count(files: &dyn Files, layout: &Layout, from: Ms, to: Ms, address: Option<&str>) -> Result<Rate> {
    counts(files, layout, from, to, address).map(|rates| rates.all)
}

/// The same, and each part of the service for itself.
pub fn counts(files: &dyn Files, layout: &Layout, from: Ms, to: Ms, address: Option<&str>) -> Result<Rates> {
    let (mut all, mut parts) = (Tally::default(), BTreeMap::<String, Tally>::new());
    let mut people = HashMap::<String, bool>::new();
    // The night may lie between: look at files written since then, one minute of slack for the buffer of the writer.
    let after = from.minus(Duration::from_mins(1));
    let recent = files.list(&layout.logs("edge"))?;
    for entry in recent.iter().filter(|e| e.name.starts_with("access-") && e.meta.modified >= after) {
        for line in files.tail(&entry.path, MOST)?.lines() {
            let Ok(line) = serde_json::from_str::<Line>(line) else { continue };
            let Some(at) = Ms::parse(&line.t) else { continue };
            let here = address.is_none_or(|a| line.up.split(':').next() == Some(a));
            if at < from || at >= to || line.up.is_empty() || line.up == "-" || !here {
                continue;
            }
            let status = line.ust.parse::<u16>().unwrap_or_default();
            all.add(&line, status, at);
            parts.entry(part(&line.path)).or_default().add(&line, status, at);
            if line.path.starts_with("/v1/") || line.path.starts_with("/api/") {
                match status {
                    200..=399 => _ = people.insert(line.ip, true),
                    401 | 403 => _ = people.entry(line.ip).or_default(),
                    _ => {}
                }
            }
        }
    }
    let served = people.values().filter(|served| **served).count();
    let people = People { served: served as u64, refused: (people.len() - served) as u64 };
    Ok(Rates { all: all.rate(), parts: parts.into_iter().map(|(part, tally)| (part, tally.rate())).collect(), people })
}

#[derive(Default)]
struct Tally {
    rate: Rate,
    /// Failed requests by address and minute.
    failed: HashMap<(String, i64), Calls>,
}

impl Tally {
    fn add(&mut self, line: &Line, status: u16, at: Ms) {
        self.rate.requests += 1;
        self.rate.refused += u64::from((400..500).contains(&status));
        let gave_up = status == 0 && line.st == 499 && line.dur >= LONG;
        let (sum, of): (_, fn(&mut Calls) -> &mut u64) = match status {
            500 | 502 | 504 => (&mut self.rate.errors, |calls| &mut calls.errors),
            503 | 529 => (&mut self.rate.busy, |calls| &mut calls.busy),
            _ if gave_up => (&mut self.rate.left, |calls| &mut calls.left),
            _ => return,
        };
        *sum += 1;
        *of(self.failed.entry((line.ip.clone(), at.get() / 60_000)).or_default()) += 1;
    }

    fn rate(self) -> Rate {
        let calls = |of: fn(&Calls) -> u64| self.failed.values().map(|failed| of(failed).div_ceil(TRIES)).sum();
        Rate {
            calls: Calls { errors: calls(|c| c.errors), busy: calls(|c| c.busy), left: calls(|c| c.left) },
            ..self.rate
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::files::{Disk, Own};

    /// Every second somebody else comes.
    pub fn line(at: Ms, status: u16, address: &str) -> String {
        let who = at.get() / 1000 % 250;
        format!(
            "{{\"t\":\"{}\",\"ip\":\"198.51.100.{who}\",\"path\":\"/v1/messages\",\"st\":{status},\"ust\":\"{status}\",\
             \"up\":\"{address}:8080\"}}\n",
            at.rfc3339()
        )
    }

    /// A whole line as nginx writes it. 499: the customer went away, and the server had not said a word.
    pub fn asked(at: Ms, path: &str, status: u16, seconds: u32, address: &str) -> String {
        let said = if status == 499 { "-".to_owned() } else { status.to_string() };
        format!(
            "{{\"t\":\"{}\",\"ip\":\"203.0.113.9\",\"m\":\"POST\",\"path\":\"{path}\",\"st\":{status},\"dur\":{seconds}.250,\
             \"ust\":\"{said}\",\"up\":\"{address}:8080\",\"ua\":\"x\"}}\n",
            at.rfc3339()
        )
    }

    #[test]
    fn requests_are_counted_by_time_and_server() {
        let dir = tempfile::tempdir().unwrap();
        let (layout, files) = (Layout::at(dir.path()), Disk { owners: false });
        files.folder(&layout.logs("edge"), Own::FOLDER).unwrap();
        let now = crate::time::Time::now(&crate::time::RealTime);
        let at = |seconds| now.minus(Duration::from_secs(seconds));
        let text = [
            line(at(500), 500, "172.30.2.12"),
            line(at(50), 200, "172.30.2.12"),
            line(at(40), 502, "172.30.2.12"),
            line(at(40), 503, "172.30.2.12"),
            line(at(30), 500, "172.30.2.11"),
            "{\"t\":\"x\"}\nnonsense\n".to_owned(),
            format!("{{\"t\":\"{}\",\"st\":404,\"ust\":\"\",\"up\":\"\"}}\n", at(20).rfc3339()),
        ];
        files.write(&layout.logs("edge").join("access-2026-12-23.log"), text.concat().as_bytes(), Own::PLAIN).unwrap();
        let green = count(&files, &layout, at(60), now, Some("172.30.2.12")).unwrap();
        assert_eq!(green, of(3, 1, 1));
        assert_eq!(count(&files, &layout, at(60), now, None).unwrap(), of(4, 2, 1));
    }

    /// The day ends between the two moments, one file is larger than what is read, and nginx writes its last line just now.
    #[test]
    fn a_new_day_a_large_file_and_half_a_line_hide_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (layout, files) = (Layout::at(dir.path()), Disk { owners: false });
        files.folder(&layout.logs("edge"), Own::FOLDER).unwrap();
        let now = crate::time::Time::now(&crate::time::RealTime);
        let at = |seconds| now.minus(Duration::from_secs(seconds));
        let mut old = vec![b'x'; usize::try_from(MOST).unwrap()];
        old.extend_from_slice(format!("\n{}", line(at(50), 500, "172.30.2.12")).as_bytes());
        let new = line(at(10), 500, "172.30.2.12") + &line(at(5), 200, "172.30.2.12") + "{\"t\":\"2026-12-2";
        files.write(&layout.logs("edge").join("access-2026-12-23.log"), &old, Own::PLAIN).unwrap();
        files.write(&layout.logs("edge").join("access-2026-12-24.log"), new.as_bytes(), Own::PLAIN).unwrap();
        let rate = count(&files, &layout, at(60), now, Some("172.30.2.12")).unwrap();
        assert_eq!((rate.requests, rate.errors), (3, 2));
    }

    /// Failed requests of as many people.
    fn of(requests: u64, errors: u64, busy: u64) -> Rate {
        Rate { requests, errors, busy, calls: Calls { errors, busy, left: 0 }, ..Rate::default() }
    }

    #[test]
    fn errors_are_judged_by_day_and_at_night() {
        let of = |requests, errors| of(requests, errors, 0);
        assert!(!of(100, 2).is_bad() && of(100, 3).is_bad());
        // One customer every few seconds, and nobody gets an answer.
        assert!(!of(2, 2).is_bad() && of(3, 3).is_bad() && of(6, 3).is_bad() && !of(7, 3).is_bad());
        assert!(!of(20, 1).is_bad() && !of(20, 2).is_bad() && of(20, 3).is_bad());
        // The same errors before the switch: the new version is not the reason.
        let before = of(1000, 30);
        assert!(!of(100, 5).is_worse_than(before) && of(100, 10).is_worse_than(before));
        assert!(of(100, 3).is_worse_than(of(50, 0)));
        assert!(of(100, 100).is_worse_than(of(100, 40)) && !of(100, 60).is_worse_than(of(100, 40)));
        // A few errors of before are no excuse.
        let one_call = |rate: Rate| Rate { calls: Calls { errors: 1, ..Calls::default() }, ..rate };
        assert!(of(3, 3).is_worse_than(of(1, 1)) && of(60, 60).is_worse_than(one_call(of(4, 3))));
        assert!(!of(30, 3).is_worse_than(of(19, 2)) && !of(3, 3).is_worse_than(of(9, 9)));
    }

    #[test]
    fn requests_that_are_refused_say_nothing() {
        let with = |rate: Rate, refused| Rate { requests: rate.requests + refused, refused, ..rate };
        for rate in [of(40, 0, 0), of(40, 1, 0), of(40, 40, 0), of(40, 0, 40), of(40, 0, 19), of(40, 3, 3)] {
            let noisy = with(rate, 1000);
            assert_eq!((rate.is_bad(), rate.is_closed()), (noisy.is_bad(), noisy.is_closed()), "{rate:?}");
            let before = of(100, 10, 10);
            assert_eq!(rate.is_worse_than(before), noisy.is_worse_than(with(before, 5000)), "{rate:?}");
            assert_eq!(rate.is_more_closed_than(before), noisy.is_more_closed_than(with(before, 5000)), "{rate:?}");
        }
    }

    /// Client libraries try three times before they give up.
    #[test]
    fn three_tries_of_one_customer_are_one_call() {
        let minute = Ms::parse("2026-12-23T03:00:00Z").unwrap();
        let line = |second: u64, ip: &str| Line {
            t: minute.plus(Duration::from_secs(second)).rfc3339(),
            ip: ip.to_owned(),
            path: "/v1/messages".to_owned(),
            st: 500,
            dur: 1.0,
            ust: "500".to_owned(),
            up: String::new(),
        };
        let calls = |lines: &[Line]| {
            let mut tally = Tally::default();
            for line in lines {
                tally.add(line, 500, Ms::parse(&line.t).unwrap());
            }
            tally.rate().calls.errors
        };
        assert_eq!(calls(&[line(1, "a"), line(2, "a"), line(5, "a")]), 1);
        assert_eq!(calls(&[line(58, "a"), line(59, "a"), line(62, "a")]), 2);
        assert_eq!(calls(&[line(1, "a"), line(2, "b"), line(5, "c")]), 3);
        assert_eq!(calls(&(0..60).map(|n| line(n, "a")).collect::<Vec<_>>()), 20);
    }

    #[test]
    fn each_part_of_the_service_is_judged_for_itself() {
        assert_eq!(part("/v1/chat/completions"), "/v1/chat");
        assert_eq!(part("/api/v1/keys/7"), "/api/v1/keys");
        assert_eq!((part("/login"), part("/"), part("")), ("/login".to_owned(), "/".to_owned(), String::new()));
        let few = |busy, errors| Rates {
            all: Rate { requests: 1000, ..of(4, errors, busy) },
            parts: BTreeMap::from([("/v1/embeddings".to_owned(), of(4, errors, busy))]),
            people: People::default(),
        };
        let said = |now: &Rates, before: &Rates| now.trouble(before).map(|bad| bad.text);
        assert!(said(&few(0, 3), &Rates::default()).unwrap().starts_with("3 of 4 requests to /v1/embeddings"));
        // Nobody asked for it before, so it may be closed on purpose.
        assert_eq!(said(&few(4, 0), &Rates::default()), None);
        assert!(said(&few(4, 0), &few(0, 0)).unwrap().contains("turned 4 of 4 requests to /v1/embeddings away"));
        assert_eq!(few(4, 0).without_busy().trouble(&few(0, 0)), None);
        assert_eq!(few(4, 0).only_errors().trouble(&few(0, 0)), None);
        assert!(few(1, 3).only_errors().trouble(&few(0, 0)).is_some());
    }

    #[test]
    fn a_closed_door_counts_when_it_was_open_before() {
        let of = |requests, busy| of(requests, 0, busy);
        assert!(!of(2, 2).is_closed() && of(3, 3).is_closed() && !of(100, 49).is_closed());
        assert!(of(100, 50).is_more_closed_than(of(1000, 100)) && !of(100, 50).is_more_closed_than(of(1000, 110)));
        assert!(!of(100, 100).is_more_closed_than(of(10, 10)), "it is closed on purpose");
        let one_call = Rate { calls: Calls { busy: 1, ..Calls::default() }, ..of(4, 3) };
        assert!(of(3, 3).is_more_closed_than(of(0, 0)) && of(60, 60).is_more_closed_than(one_call));
        // The old server was dead, and nginx said 502. This one lives and only finds no model maker.
        assert!(!of(60, 60).is_more_closed_than(super::tests::of(60, 60, 0)));
    }

    #[test]
    fn wrong_keys_count_by_people() {
        let is_bad = |served, refused, before: (u64, u64)| {
            People { served, refused }.trouble(People { served: before.0, refused: before.1 }).is_some()
        };
        assert!(is_bad(0, 10, (10, 0)) && is_bad(1, 10, (50, 50)));
        assert!(!is_bad(2, 10, (100, 0)), "some keys are right");
        assert!(!is_bad(0, 9, (100, 0)), "too few people");
        assert!(!is_bad(0, 100, (9, 0)) && !is_bad(0, 100, (10, 11)), "it was so before");
    }
}
