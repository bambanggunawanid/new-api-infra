//! The access log of the public door: one JSON object per line, one file per day.

use std::collections::BTreeMap;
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

/// What the checks need of one request.
#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Line {
    t: String,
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
    /// An error of ours: 500, 502, 504.
    pub errors: u64,
    /// The server turned them away: paused, busy, or no provider for the model.
    pub busy: u64,
    /// The customer went away after a long time without a word from the server.
    pub left: u64,
    /// The server says that the customer is wrong: no such key, no credit, no such address.
    pub refused: u64,
}

impl Rate {
    fn add(&mut self, line: &Line) {
        let status = line.ust.parse::<u16>().unwrap_or_default();
        self.requests += 1;
        self.errors += u64::from(matches!(status, 500 | 502 | 504));
        self.busy += u64::from(matches!(status, 503 | 529));
        self.left += u64::from(status == 0 && line.st == 499 && line.dur >= LONG);
        self.refused += u64::from((400..500).contains(&status));
    }

    /// At least three errors that are more than 2 % of at least 20 requests, or at night, when few people come, half of
    /// all. One or two say nothing: the best server has them now and then.
    pub const fn is_bad(self) -> bool {
        self.errors >= 3
            && ((self.requests >= 20 && self.errors * 50 > self.requests) || self.errors * 2 >= self.requests)
    }

    /// Half of all customers or more were turned away.
    pub const fn is_closed(self) -> bool {
        self.busy >= 3 && self.busy * 2 >= self.requests
    }

    /// Half of all customers or more waited in vain.
    pub const fn is_silent(self) -> bool {
        self.left >= 3 && self.left * 2 >= self.requests
    }

    /// Whether the share that is turned away has grown by at least 40 of 100 since `before`. A model maker that is down
    /// turns away as many with every version of ours.
    pub const fn is_more_closed_than(self, before: Self) -> bool {
        has_grown((self.busy, self.requests), (before.busy, before.requests))
    }

    pub const fn is_more_silent_than(self, before: Self) -> bool {
        has_grown((self.left, self.requests), (before.left, before.requests))
    }

    /// Whether errors are more than three times as frequent as in `before`, or 40 more of 100.
    pub const fn is_worse_than(self, before: Self) -> bool {
        self.errors * weight(before.errors, before.requests) > 3 * before.errors * self.requests
            || has_grown((self.errors, self.requests), (before.errors, before.requests))
    }

    /// Whether nine of ten are refused now, where at least half were served before. One program with a wrong key can make
    /// many such requests, so this needs enough of them on both sides.
    pub const fn refuses_all_unlike(self, before: Self) -> bool {
        self.requests >= 20
            && before.requests >= 20
            && self.refused * 10 >= self.requests * 9
            && before.refused * 2 <= before.requests
    }

    /// `to`: which requests these are, for the text.
    fn trouble(self, before: Self, to: &str) -> Option<String> {
        let Self { requests, errors, busy, left, refused } = self;
        if self.is_bad() && self.is_worse_than(before) {
            Some(format!("{errors} of {requests} requests{to} ended in an error of the new server."))
        } else if self.is_closed() && self.is_more_closed_than(before) {
            Some(format!("The new server turned {busy} of {requests} requests{to} away."))
        } else if self.is_silent() && self.is_more_silent_than(before) {
            Some(format!("{left} of {requests} requests{to} got no answer from the new server."))
        } else if self.refuses_all_unlike(before) {
            Some(format!("The new server refused {refused} of {requests} requests{to}. The one before served them."))
        } else {
            None
        }
    }
}

/// What a count of before is compared with. One error of a single request would be "all of them" and excuse everything:
/// fewer than three are weighed as if at least twenty people had come.
const fn weight(count: u64, requests: u64) -> u64 {
    if count < 3 && requests < 20 { 20 } else { requests }
}

const fn has_grown(now: (u64, u64), before: (u64, u64)) -> bool {
    let weight = weight(before.0, before.1);
    now.1 > 0 && 10 * now.0 * weight >= 10 * before.0 * now.1 + 4 * now.1 * weight
}

/// The requests of a server, all together and by part of the service: a format that few people use can fail completely and
/// be lost among the others.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rates {
    pub all: Rate,
    pub parts: BTreeMap<String, Rate>,
}

impl Rates {
    /// Only what can be compared with later: `state.json` is read by people.
    #[must_use]
    pub fn short(self) -> Self {
        let mut parts: Vec<_> = self.parts.into_iter().filter(|(_, rate)| rate.requests >= 3).collect();
        parts.sort_by_key(|(_, rate)| std::cmp::Reverse(rate.requests));
        parts.truncate(PARTS);
        Self { all: self.all, parts: parts.into_iter().collect() }
    }

    /// For the time when all are turned away on purpose.
    #[must_use]
    pub fn without_busy(mut self) -> Self {
        for rate in self.parts.values_mut().chain([&mut self.all]) {
            rate.busy = 0;
        }
        self
    }

    /// Why this server is not good enough, compared with the one `before`.
    pub fn trouble(&self, before: &Self) -> Option<String> {
        self.all.trouble(before.all, "").or_else(|| {
            self.parts.iter().find_map(|(part, now)| {
                let known = before.parts.get(part).copied();
                // An error is one wherever it comes from. That a part is closed can be right, and only somebody who asked
                // the old server for it knows whether it was open.
                let now = if known.is_some() { *now } else { Rate { busy: 0, left: 0, ..*now } };
                now.trouble(known.unwrap_or_default(), &format!(" to {part}"))
            })
        })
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
    let mut rates = Rates::default();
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
            rates.all.add(&line);
            rates.parts.entry(part(&line.path)).or_default().add(&line);
        }
    }
    Ok(rates)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::files::{Disk, Own};

    pub fn line(at: Ms, status: u16, address: &str) -> String {
        format!("{{\"t\":\"{}\",\"st\":{status},\"ust\":\"{status}\",\"up\":\"{address}:8080\"}}\n", at.rfc3339())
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
        let of = |requests, errors, busy| Rate { requests, errors, busy, ..Rate::default() };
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

    #[test]
    fn errors_are_judged_by_day_and_at_night() {
        let of = |requests, errors| Rate { requests, errors, ..Rate::default() };
        assert!(!of(100, 2).is_bad() && of(100, 3).is_bad());
        // One customer every few seconds, and nobody gets an answer.
        assert!(!of(2, 2).is_bad() && of(3, 3).is_bad() && of(6, 3).is_bad() && !of(7, 3).is_bad());
        // The same errors before the switch: the new version is not the reason.
        let before = of(1000, 30);
        assert!(!of(100, 5).is_worse_than(before) && of(100, 10).is_worse_than(before));
        assert!(of(100, 3).is_worse_than(of(50, 0)));
        assert!(!of(3, 3).is_worse_than(of(9, 9)));
        // One error is no sign, and one of before is no excuse.
        assert!(!of(20, 1).is_bad() && !of(20, 2).is_bad() && of(20, 3).is_bad());
        assert!(of(3, 3).is_worse_than(of(1, 1)) && of(100, 100).is_worse_than(of(100, 40)));
        assert!(!of(30, 3).is_worse_than(of(19, 2)) && !of(100, 60).is_worse_than(of(100, 40)));
    }

    #[test]
    fn each_part_of_the_service_is_judged_for_itself() {
        assert_eq!(part("/v1/chat/completions"), "/v1/chat");
        assert_eq!(part("/api/v1/keys/7"), "/api/v1/keys");
        assert_eq!((part("/login"), part("/"), part("")), ("/login".to_owned(), "/".to_owned(), String::new()));
        let of = |busy, errors| {
            let rate = Rate { requests: 4, busy, errors, ..Rate::default() };
            Rates { all: Rate { requests: 1000, ..rate }, parts: BTreeMap::from([("/v1/embeddings".to_owned(), rate)]) }
        };
        assert!(of(0, 3).trouble(&Rates::default()).unwrap().starts_with("3 of 4 requests to /v1/embeddings"));
        // Nobody asked for it before, so it may be closed on purpose.
        assert_eq!(of(4, 0).trouble(&Rates::default()), None);
        assert!(of(4, 0).trouble(&of(0, 0)).unwrap().contains("turned 4 of 4 requests to /v1/embeddings away"));
        assert_eq!(of(4, 0).trouble(&of(4, 0)), None);
    }

    #[test]
    fn a_closed_door_counts_when_it_was_open_before() {
        let of = |requests, busy| Rate { requests, busy, ..Rate::default() };
        assert!(!of(2, 2).is_closed() && of(3, 3).is_closed() && !of(100, 49).is_closed());
        assert!(of(100, 50).is_more_closed_than(of(1000, 100)) && !of(100, 50).is_more_closed_than(of(1000, 110)));
        assert!(!of(100, 100).is_more_closed_than(of(10, 10)), "it is closed on purpose");
        assert!(of(3, 3).is_more_closed_than(of(0, 0)) && of(3, 3).is_more_closed_than(of(1, 1)));
    }
}
