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
/// Among strangers so many must be turned away before it counts. One program that loops is one of them, or a few.
const STRANGERS: u64 = 10;
/// How many customers of the old server are remembered. `state.json` is read by people.
const CUSTOMERS: usize = 2000;

/// What the checks need of one request.
#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Line {
    t: String,
    /// The customer's address.
    #[serde(default)]
    ip: String,
    #[serde(default)]
    m: String,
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
    /// Addresses that asked, and those of them that got nothing but trouble.
    pub people: u64,
    pub lost: u64,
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

    /// At least three calls that are more than 2 % of all requests.
    pub const fn is_bad(self) -> bool {
        self.calls.errors >= ENOUGH && self.errors * 50 > self.asked()
    }

    /// Half of all requests and of all people or more were turned away. One program that asks for a paused model again and
    /// again makes many requests.
    pub const fn is_closed(self) -> bool {
        self.calls.busy >= ENOUGH && self.busy * 2 >= self.asked() && self.lost * 2 >= self.people
    }

    /// Half of them or more waited in vain.
    pub const fn is_silent(self) -> bool {
        self.calls.left >= ENOUGH && self.left * 2 >= self.asked() && self.lost * 2 >= self.people
    }

    /// Whether errors are more than three times as frequent as in `before`, or 40 more of 100. In both cases three more than
    /// the old server would have had: where one in a hundred fails, two together are no news.
    pub const fn is_worse_than(self, before: Self) -> bool {
        // Fewer than three failed calls may be a bad moment at night. It excuses nobody.
        let (then, of) = if before.calls.errors < ENOUGH && before.asked() < FEW {
            (before.calls.errors, FEW)
        } else {
            (before.errors, before.asked())
        };
        let (errors, asked) = (self.errors, self.asked());
        errors * of >= then * asked + ENOUGH * of
            && (errors * of > 3 * then * asked || has_grown((errors, asked), (then, of)))
    }

    /// Without those whom the server could not help because of something outside.
    const fn at_home(self) -> Self {
        Self { requests: self.requests - self.busy - self.left, busy: 0, left: 0, ..self }
    }
}

/// By at least 40 of 100.
const fn has_grown(now: (u64, u64), then: (u64, u64)) -> bool {
    now.1 > 0 && 10 * now.0 * then.1 >= 10 * then.0 * now.1 + 4 * now.1 * then.1
}

/// What one customer got in one part of the service.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Fate {
    pub good: u64,
    /// Turned away, or left without a word: the server could not help.
    pub busy: u64,
    pub left: u64,
    /// As calls.
    pub calls: u64,
    /// The server says that the customer is wrong, or had an error.
    pub refused: u64,
}

impl Fate {
    const fn vain(self) -> (u64, u64) {
        (self.busy + self.left, self.good + self.busy + self.left)
    }

    /// The same with everything that was refused or ended in an error.
    const fn failed(self) -> (u64, u64) {
        let (vain, all) = self.vain();
        (vain + self.refused, all + self.refused)
    }

    /// Nothing good comes any more, or at least half fails, and that was not so before. A limit that is much too low, or
    /// questions of one kind that are not understood any more, leave some good answers.
    const fn is_lost(self, before: Self) -> bool {
        let ((vain, all), (failed, of)) = (self.vain(), self.failed());
        self.good == 0
            || (vain * 2 >= all && has_grown((vain, all), before.vain()))
            || (failed >= ENOUGH && failed * 2 >= of && has_grown((failed, of), before.failed()))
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
    /// These two can also come from outside, when a model maker is down, or from an operator who stopped something.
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
    /// By part and address, such as `/v1/messages 198.51.100.7`.
    pub customers: BTreeMap<String, Fate>,
}

impl Rates {
    /// Only what can be compared with later.
    #[must_use]
    pub fn short(self) -> Self {
        let mut parts: Vec<_> = self.parts.into_iter().filter(|(_, rate)| rate.asked() >= 3).collect();
        parts.sort_by_key(|(_, rate)| std::cmp::Reverse(rate.requests));
        parts.truncate(PARTS);
        let mut customers: Vec<_> = self.customers.into_iter().filter(|(_, fate)| fate.good > 0).collect();
        // Hundreds of visitors who look at pages must not push out those who pay.
        customers.sort_by_key(|(who, fate)| (!who.starts_with("/v1/"), std::cmp::Reverse(fate.good)));
        customers.truncate(CUSTOMERS);
        Self { parts: parts.into_iter().collect(), customers: customers.into_iter().collect(), ..self }
    }

    /// Whether this server has more errors of its own than the one `before`. `outside`: it cannot help some customers for a
    /// reason that is not its own.
    pub fn errors(&self, before: &Self, outside: bool) -> Option<Bad> {
        let judge = |now: Rate, before: Rate, to: &str| {
            let now = if outside { now.at_home() } else { now };
            let text =
                || format!("{} of {} requests{to} ended in an error of the new server.", now.errors, now.asked());
            (now.is_bad() && now.is_worse_than(before)).then(|| Bad { why: Why::Errors, text: text() })
        };
        let part = |(part, now): (&String, &Rate)| {
            judge(*now, before.parts.get(part).copied().unwrap_or_default(), &format!(" to {part}"))
        };
        judge(self.all, before.all, "").or_else(|| self.parts.iter().find_map(part))
    }

    /// Whether customers whom the server `before` served are lost now, whatever they are told: in one part of the service
    /// half of them and at least three, or those who made half of the requests and are turned away again and again.
    ///
    /// Whoever was not served before says nothing: a scanner, a thief who tries keys, a program that asks for a paused model.
    /// One customer who is refused says nothing either: an empty balance looks the same.
    pub fn losses(&self, before: &Self, outside: bool) -> Option<Bad> {
        let mut parts = BTreeMap::<&str, Losses>::new();
        for (who, now) in &self.customers {
            let Some(then) = before.customers.get(who).filter(|then| then.good > 0) else { continue };
            if outside && now.vain().0 > 0 {
                continue;
            }
            let part = parts.entry(who.split(' ').next().unwrap_or_default()).or_default();
            part.people += 1;
            part.requests += then.good;
            for (sum, fate) in [(&mut part.now, now), (&mut part.then, then)] {
                *sum = (sum.0 + fate.vain().0, sum.1 + fate.vain().1);
            }
            part.calls_then += then.calls;
            if now.is_lost(*then) && now.vain().0 < now.refused {
                part.refused += 1;
            } else if now.is_lost(*then) {
                part.waiting += 1;
                part.silent += u64::from(now.left > now.busy);
                part.calls += now.calls;
                part.lost_requests += then.good;
            }
        }
        let known = parts.into_iter().find_map(|(part, losses)| losses.judge(part));
        known.or_else(|| if outside { None } else { self.strangers(before) })
    }

    /// Programs that run somewhere in a cloud come from another address each time, and nobody of them is known. Then most of
    /// all who ask must be turned away in a part of the service that was open before.
    fn strangers(&self, before: &Self) -> Option<Bad> {
        self.parts.iter().find_map(|(part, now)| {
            let then = before.parts.get(part)?;
            let (why, how) = match () {
                () if now.is_closed() => (Why::Busy, "turned away"),
                () if now.is_silent() => (Why::Silent, "left without an answer"),
                () => return None,
            };
            let text =
                || format!("{} of {} people who ask for {part} are {how} by the new server.", now.lost, now.people);
            let vain = |rate: &Rate| (rate.busy + rate.left, rate.asked());
            (now.lost >= STRANGERS && then.asked() > 0 && has_grown(vain(now), vain(then)))
                .then(|| Bad { why, text: text() })
        })
    }
}

/// Customers of one part of the service whom the old server served.
#[derive(Default)]
struct Losses {
    people: u64,
    /// What they asked before.
    requests: u64,
    /// The lost ones: most of what they get is a refusal or an error.
    refused: u64,
    /// Or they are turned away or left without an answer. How many of them the second, in how many calls, and what they
    /// asked before.
    waiting: u64,
    silent: u64,
    calls: u64,
    lost_requests: u64,
    /// How much was in vain for everybody, now and before, and in how many calls before.
    now: (u64, u64),
    then: (u64, u64),
    calls_then: u64,
}

impl Losses {
    fn judge(mut self, part: &str) -> Option<Bad> {
        // A maker has had too much to do since before the switch. Then some always have bad luck, with both servers.
        if self.calls_then >= ENOUGH && !has_grown(self.now, self.then) {
            self.people -= self.waiting;
            self.waiting = 0;
        }
        let Self { people, refused, waiting, silent, .. } = self;
        let lost = refused + waiting;
        let many = lost >= ENOUGH && lost * 2 >= people;
        if !many && (waiting == 0 || self.calls < ENOUGH || self.lost_requests * 2 < self.requests) {
            return None;
        }
        let (kind, words) =
            if silent * 2 > waiting { (Why::Silent, "get no answer from") } else { (Why::Busy, "are turned away by") };
        let why = if waiting > 0 { kind } else { Why::Refused };
        let how = if refused > waiting { "are refused by" } else { words };
        let most = if many { "" } else { " They made most of the requests." };
        let text =
            format!("{lost} of {people} customers of {part} {how} the new server. The one before served them.{most}");
        Some(Bad { why, text })
    }
}

/// `/v1/chat` of `/v1/chat/completions`, `/api/v1/keys` of `/api/v1/keys/7`.
fn part(path: &str) -> String {
    // Tools count before they ask, and that may go on when no question gets an answer.
    let words = if path.starts_with("/api/") || path.ends_with("/count_tokens") { 3 } else { 2 };
    path.split('/').skip(1).take(words).fold(String::new(), |all, word| all + "/" + word)
}

fn is_api(path: &str) -> bool {
    path.starts_with("/v1/") || path.starts_with("/api/")
}

/// Counts the requests between two moments. With `address`: only those that went to this server.
pub fn count(files: &dyn Files, layout: &Layout, from: Ms, to: Ms, address: Option<&str>) -> Result<Rate> {
    counts(files, layout, from, to, address).map(|rates| rates.all)
}

/// The same, and each part of the service and each customer for itself.
pub fn counts(files: &dyn Files, layout: &Layout, from: Ms, to: Ms, address: Option<&str>) -> Result<Rates> {
    let (mut all, mut parts) = (Tally::default(), BTreeMap::<String, Tally>::new());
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
            all.add(&line, at);
            parts.entry(part(&line.path)).or_default().add(&line, at);
        }
    }
    let mut customers = BTreeMap::new();
    for (part, tally) in &parts {
        for (ip, fate) in tally.fates() {
            if fate.failed().1 > 0 {
                customers.insert(format!("{part} {ip}"), fate);
            }
        }
    }
    Ok(Rates {
        all: all.rate(),
        parts: parts.into_iter().map(|(part, tally)| (part, tally.rate())).collect(),
        customers,
    })
}

#[derive(Default)]
struct Tally {
    rate: Rate,
    /// By address and minute.
    fates: HashMap<(String, i64), (Fate, u64)>,
}

impl Tally {
    fn add(&mut self, line: &Line, at: Ms) {
        let rate = &mut self.rate;
        rate.requests += 1;
        let status = line.ust.parse::<u16>().unwrap_or_default();
        let gave_up = status == 0 && line.st == 499 && line.dur >= LONG;
        let (fate, errors) = self.fates.entry((line.ip.clone(), at.get() / 60_000)).or_default();
        let sums: [&mut u64; 2] = match status {
            500 | 502 | 504 => {
                *errors += 1;
                [&mut rate.errors, &mut fate.refused]
            }
            503 | 529 => [&mut rate.busy, &mut fate.busy],
            // People mistype their password, and the form comes back.
            422 if !is_api(&line.path) => return rate.refused += 1,
            400..=499 => [&mut rate.refused, &mut fate.refused],
            _ if gave_up => [&mut rate.left, &mut fate.left],
            // A browser asks with OPTIONS before it shows its key. That gets an answer from every server.
            200..=399 if line.m != "OPTIONS" => return fate.good += 1,
            _ => return,
        };
        sums.into_iter().for_each(|sum| *sum += 1);
    }

    /// What each address got in the whole time.
    fn fates(&self) -> HashMap<&str, Fate> {
        let mut all = HashMap::<&str, Fate>::new();
        for ((ip, _), (fate, _)) in &self.fates {
            let sum = all.entry(ip).or_default();
            sum.good += fate.good;
            sum.busy += fate.busy;
            sum.left += fate.left;
            sum.calls += (fate.busy + fate.left).div_ceil(TRIES);
            sum.refused += fate.refused;
        }
        all
    }

    fn rate(self) -> Rate {
        let calls = |of: fn(&(Fate, u64)) -> u64| self.fates.values().map(|fate| of(fate).div_ceil(TRIES)).sum();
        let calls = Calls { errors: calls(|f| f.1), busy: calls(|f| f.0.busy), left: calls(|f| f.0.left) };
        let people = self.fates();
        let asked = people.values().filter(|fate| fate.vain().1 > 0);
        let lost = asked.clone().filter(|fate| fate.good == 0).count();
        Rate { calls, people: asked.count() as u64, lost: lost as u64, ..self.rate }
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
        let without_people = |rate: Rate| Rate { people: 0, lost: 0, ..rate };
        assert_eq!((green.people, green.lost), (2, 1));
        assert_eq!(without_people(green), without_people(of(3, 1, 1)));
        assert_eq!(without_people(count(&files, &layout, at(60), now, None).unwrap()), without_people(of(4, 2, 1)));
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
        let calls = Calls { errors, busy, left: 0 };
        Rate { requests, errors, busy, calls, people: requests, lost: busy, ..Rate::default() }
    }

    #[test]
    fn errors_are_judged_by_day_and_at_night() {
        let of = |requests, errors| of(requests, errors, 0);
        assert!(!of(100, 2).is_bad() && of(100, 3).is_bad());
        // One customer every few seconds, and nobody gets an answer.
        assert!(!of(2, 2).is_bad() && of(3, 3).is_bad() && of(7, 3).is_bad() && of(19, 9).is_bad());
        assert!(!of(20, 1).is_bad() && !of(20, 2).is_bad() && of(20, 3).is_bad());
        // The same errors before the switch: the new version is not the reason.
        let before = of(1000, 30);
        assert!(!of(100, 5).is_worse_than(before) && of(100, 10).is_worse_than(before));
        assert!(of(100, 3).is_worse_than(of(50, 0)));
        assert!(of(100, 100).is_worse_than(of(100, 40)) && !of(100, 60).is_worse_than(of(100, 40)));
        // A few errors of before are no excuse.
        let one_call = |rate: Rate| Rate { calls: Calls { errors: 1, ..Calls::default() }, ..rate };
        assert!(of(4, 4).is_worse_than(of(1, 1)) && of(60, 60).is_worse_than(one_call(of(4, 3))));
        assert!(!of(30, 3).is_worse_than(of(19, 2)) && !of(3, 3).is_worse_than(of(9, 9)));
        // One in a hundred fails all the time.
        assert!(!of(60, 3).is_worse_than(of(300, 3)) && of(60, 4).is_worse_than(of(300, 3)));
    }

    #[test]
    fn requests_that_are_refused_say_nothing() {
        let with = |rate: Rate, refused| Rate { requests: rate.requests + refused, refused, ..rate };
        for rate in [of(40, 0, 0), of(40, 1, 0), of(40, 40, 0), of(40, 0, 40), of(40, 0, 19), of(40, 3, 3)] {
            let noisy = with(rate, 1000);
            assert_eq!((rate.is_bad(), rate.is_closed()), (noisy.is_bad(), noisy.is_closed()), "{rate:?}");
            let before = of(100, 10, 10);
            assert_eq!(rate.is_worse_than(before), noisy.is_worse_than(with(before, 5000)), "{rate:?}");
        }
    }

    /// Client libraries try three times before they give up.
    #[test]
    fn three_tries_of_one_customer_are_one_call() {
        let minute = Ms::parse("2026-12-23T03:00:00Z").unwrap();
        let line = |second: u64, ip: &str| Line {
            t: minute.plus(Duration::from_secs(second)).rfc3339(),
            ip: ip.to_owned(),
            m: "POST".to_owned(),
            path: "/v1/messages".to_owned(),
            st: 500,
            dur: 1.0,
            ust: "500".to_owned(),
            up: String::new(),
        };
        let calls = |lines: &[Line]| {
            let mut tally = Tally::default();
            for line in lines {
                tally.add(line, Ms::parse(&line.t).unwrap());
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
        let few = Rates {
            all: Rate { requests: 1000, ..of(4, 3, 0) },
            parts: BTreeMap::from([("/v1/embeddings".to_owned(), of(4, 3, 0))]),
            ..Rates::default()
        };
        assert!(few.errors(&Rates::default(), false).unwrap().text.starts_with("3 of 4 requests to /v1/embeddings"));
        assert_eq!(few.errors(&few, false), None);
    }

    /// One in fifty is an error, and the makers turn away half of the others.
    #[test]
    fn an_outage_does_not_hide_errors_of_ours() {
        let all = |rate| Rates { all: rate, ..Rates::default() };
        let now = all(of(200, 3, 100));
        assert_eq!(now.errors(&Rates::default(), false), None);
        assert!(now.errors(&Rates::default(), true).is_some());
    }

    fn customers(of: &[(&str, Fate)]) -> Rates {
        let customers = of.iter().map(|(who, fate)| (format!("/v1/messages {who}"), *fate)).collect();
        Rates { customers, ..Rates::default() }
    }

    fn good(good: u64) -> Fate {
        Fate { good, ..Fate::default() }
    }

    fn busy(good: u64, busy: u64) -> Fate {
        Fate { good, busy, calls: busy, ..Fate::default() }
    }

    fn refused(refused: u64) -> Fate {
        Fate { refused, ..Fate::default() }
    }

    #[test]
    fn whoever_was_served_and_is_not_any_more_is_lost() {
        let before = customers(&[("a", good(9)), ("b", good(1)), ("c", good(2)), ("d", good(1)), ("e", good(1))]);
        let why = |now: &[(&str, Fate)], outside| customers(now).losses(&before, outside).map(|bad| bad.why);
        // Three people, for whatever reason, and as many as are served at the most.
        assert_eq!(why(&[("b", refused(1)), ("c", refused(1)), ("d", refused(9))], false), Some(Why::Refused));
        assert_eq!(why(&[("b", refused(1)), ("c", busy(0, 1)), ("d", refused(1))], false), Some(Why::Busy));
        assert_eq!(why(&[("b", refused(1)), ("c", refused(1)), ("d", good(1))], false), None);
        let four = [("b", refused(1)), ("c", refused(1)), ("d", refused(1)), ("a", good(1))];
        assert!(why(&four, false).is_some());
        // Nobody knows these.
        assert_eq!(why(&[("x", refused(1)), ("y", busy(0, 9)), ("z", refused(1))], false), None);
        // The one who asks most is turned away, or only a small one.
        assert_eq!(why(&[("a", busy(0, 3)), ("b", good(5)), ("c", good(5))], false), Some(Why::Busy));
        assert_eq!(why(&[("a", good(9)), ("b", busy(0, 9)), ("c", good(5))], false), None);
        assert_eq!(why(&[("a", busy(0, 2))], false), None);
        // A maker has turned away eight of ten since before the switch.
        let poor = customers(&[("a", busy(2, 8)), ("b", busy(1, 9)), ("c", busy(3, 7))]);
        let now = customers(&[("a", busy(0, 4)), ("b", busy(0, 5)), ("c", busy(0, 3))]);
        assert_eq!(now.losses(&poor, false), None);
        // One of those who are refused now had a 503 as well. That excuses nothing.
        let now = customers(&[("a", refused(4)), ("b", Fate { busy: 1, ..refused(5) }), ("c", refused(3))]);
        assert_eq!(now.losses(&poor, false).map(|bad| bad.why), Some(Why::Refused));
        // An empty balance looks like this.
        assert_eq!(why(&[("a", refused(99))], false), None);
        // The reason is outside: then only those count who have nothing to do with it.
        assert_eq!(why(&[("a", busy(0, 3)), ("b", refused(1)), ("c", good(1))], true), None);
        assert_eq!(
            why(&[("a", busy(1, 9)), ("b", refused(1)), ("c", refused(1)), ("d", refused(1))], true),
            Some(Why::Refused)
        );
    }

    #[test]
    fn strangers_count_when_they_are_many_and_the_door_was_open() {
        let part = |people, lost| {
            let rate = Rate { people, lost, ..of(people, 0, lost) };
            Rates { parts: BTreeMap::from([("/v1/messages".to_owned(), rate)]), ..Rates::default() }
        };
        let is_bad =
            |now: (u64, u64), then: (u64, u64)| part(now.0, now.1).losses(&part(then.0, then.1), false).is_some();
        assert!(is_bad((10, 10), (30, 0)) && is_bad((100, 60), (100, 10)));
        assert!(!is_bad((9, 9), (30, 0)), "too few");
        assert!(!is_bad((100, 60), (100, 30)) && !is_bad((100, 49), (100, 0)), "not much worse, or most are served");
        assert_eq!(part(50, 50).losses(&Rates::default(), false), None, "nobody asked for it before");
        assert_eq!(part(50, 50).losses(&part(50, 0), true), None, "the reason is outside");
    }

    #[test]
    fn a_customer_is_compared_with_himself() {
        // One in ten was turned away before, and half of all now.
        assert!(busy(5, 5).is_lost(busy(9, 1)));
        assert!(!busy(6, 4).is_lost(good(9)), "most are served");
        assert!(!busy(3, 7).is_lost(busy(5, 5)), "it was not much better before");
        let mixed = |good, refused| Fate { good, refused, ..Fate::default() };
        assert!(refused(1).is_lost(good(1)) && !mixed(1, 2).is_lost(good(1)) && mixed(1, 9).is_lost(good(1)));
        assert!(!mixed(1, 9).is_lost(mixed(1, 9)), "this one runs against a limit all the time");
    }

    #[test]
    fn a_closed_door_and_silence_need_requests_and_people() {
        let closed = |requests, busy, people, lost| Rate { people, lost, ..of(requests, 0, busy) }.is_closed();
        assert!(closed(3, 3, 3, 3) && !closed(2, 2, 2, 2) && !closed(100, 49, 9, 9));
        assert!(!closed(100, 90, 9, 1), "one program that asks for a paused model all the time");
        let calls = Calls { left: 3, ..Calls::default() };
        assert!(Rate { requests: 3, left: 3, calls, people: 1, lost: 1, ..Rate::default() }.is_silent());
    }
}
