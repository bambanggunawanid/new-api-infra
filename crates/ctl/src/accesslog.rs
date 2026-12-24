//! The access log of the public door: one JSON object per line, one file per day.

use std::time::Duration;

use blance_common::Ms;
use serde::Deserialize;

use crate::files::Files;
use crate::layout::Layout;
use crate::trouble::Result;

/// How much of the newest files is read. At 400 bytes a line that is about 40.000 requests.
const MOST: u64 = 16 * 1024 * 1024;

/// What the checks need of one request.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
struct Line {
    t: String,
    /// Status that the server gave to nginx. nginx replaces some of them for the customer.
    #[serde(default)]
    ust: String,
    #[serde(default)]
    up: String,
}

/// Requests that reached a server, and how they ended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rate {
    pub requests: u64,
    /// An error of ours: 500, 502, 504.
    pub errors: u64,
    /// The server turned them away: paused, busy, or no provider for the model.
    pub busy: u64,
}

impl Rate {
    /// More than 2 % of at least 20 requests, or at night, when few people come, at least 3 that are half of all.
    pub const fn is_bad(self) -> bool {
        (self.requests >= 20 && self.errors * 50 > self.requests)
            || (self.errors >= 3 && self.errors * 2 >= self.requests)
    }

    /// Half of all customers or more were turned away.
    pub const fn is_closed(self) -> bool {
        self.busy >= 3 && self.busy * 2 >= self.requests
    }

    /// Whether the share that is turned away has grown by at least 40 of 100 since `before`. A model maker that is down
    /// turns away as many with every version of ours.
    pub const fn is_more_closed_than(self, before: Self) -> bool {
        before.requests == 0
            || 10 * self.busy * before.requests
                >= 10 * before.busy * self.requests + 4 * self.requests * before.requests
    }

    /// Whether errors are more than three times as frequent as in `before`.
    pub const fn is_worse_than(self, before: Self) -> bool {
        self.errors * before.requests > 3 * before.errors * self.requests || before.requests == 0
    }
}

/// Counts the requests between two moments. With `address`: only those that went to this server.
pub fn count(files: &dyn Files, layout: &Layout, from: Ms, to: Ms, address: Option<&str>) -> Result<Rate> {
    let mut rate = Rate::default();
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
            rate.requests += 1;
            rate.errors += u64::from(matches!(line.ust.as_str(), "500" | "502" | "504"));
            rate.busy += u64::from(matches!(line.ust.as_str(), "503" | "529"));
        }
    }
    Ok(rate)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::files::{Disk, Own};

    pub fn line(at: Ms, status: u16, address: &str) -> String {
        format!("{{\"t\":\"{}\",\"st\":{status},\"ust\":\"{status}\",\"up\":\"{address}:8080\"}}\n", at.rfc3339())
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
        assert_eq!(green, Rate { requests: 3, errors: 1, busy: 1 });
        assert_eq!(count(&files, &layout, at(60), now, None).unwrap(), Rate { requests: 4, errors: 2, busy: 1 });
    }

    #[test]
    fn errors_are_judged_by_day_and_at_night() {
        let of = |requests, errors| Rate { requests, errors, busy: 0 };
        assert!(!of(100, 2).is_bad() && of(100, 3).is_bad());
        // One customer every few seconds, and nobody gets an answer.
        assert!(!of(2, 2).is_bad() && of(3, 3).is_bad() && of(6, 3).is_bad() && !of(7, 3).is_bad());
        // The same errors before the switch: the new version is not the reason.
        let before = of(1000, 30);
        assert!(!of(100, 5).is_worse_than(before) && of(100, 10).is_worse_than(before));
        assert!(of(100, 3).is_worse_than(of(50, 0)));
        assert!(!of(3, 3).is_worse_than(of(9, 9)));
    }

    #[test]
    fn a_closed_door_counts_when_it_was_open_before() {
        let of = |requests, busy| Rate { requests, errors: 0, busy };
        assert!(!of(2, 2).is_closed() && of(3, 3).is_closed() && !of(100, 49).is_closed());
        assert!(of(100, 50).is_more_closed_than(of(1000, 100)) && !of(100, 50).is_more_closed_than(of(1000, 110)));
        assert!(!of(100, 100).is_more_closed_than(of(10, 10)), "it is closed on purpose");
        assert!(of(3, 3).is_more_closed_than(of(0, 0)));
    }
}
