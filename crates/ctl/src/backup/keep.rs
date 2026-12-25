//! Names of copies, and which ones may go.

use crate::files::Entry;

/// So many copies stay whatever their age, so a machine that was off for a month does not delete its last one.
const ALWAYS: usize = 3;

/// `blance-20261223T023000.db.zst.age`
pub fn name(stamp: &str) -> String {
    format!("blance-{stamp}.db.zst.age")
}

pub fn journal_name(stamp: &str) -> String {
    format!("journal-{stamp}.jsonl.zst.age")
}

/// The checksums of all files of one copy, as `sha256sum --check` reads them.
pub fn sums_name(stamp: &str) -> String {
    format!("{}.sha256", name(stamp))
}

/// What was found in the copy when it was made.
pub fn slip_name(stamp: &str) -> String {
    format!("blance-{stamp}.json")
}

/// The stamp of a copy, or `None` for another file.
pub fn stamp_of(name: &str) -> Option<&str> {
    stamp(name.strip_prefix("blance-")?.strip_suffix(".db.zst.age")?)
}

/// The stamp of a journal, or `None` for another file.
pub fn journal_stamp_of(name: &str) -> Option<&str> {
    stamp(name.strip_prefix("journal-")?.strip_suffix(".jsonl.zst.age")?)
}

/// The stamp of what was found, or `None` for another file.
pub fn slip_stamp_of(name: &str) -> Option<&str> {
    stamp(name.strip_prefix("blance-")?.strip_suffix(".json")?)
}

/// The stamp of any file that belongs to a copy.
pub fn stamp_in(name: &str) -> Option<&str> {
    let rest = name.strip_prefix("blance-").or_else(|| name.strip_prefix("journal-"))?;
    stamp(rest.get(..15)?).filter(|_| !name.contains('/'))
}

fn stamp(stamp: &str) -> Option<&str> {
    let fine = stamp.len() == 15
        && stamp.bytes().enumerate().all(|(i, b)| if i == 8 { b == b'T' } else { b.is_ascii_digit() });
    fine.then_some(stamp)
}

/// The day folder of a stamp: `20261223T…` lies in `2026-12-23`.
pub fn folder(stamp: &str) -> String {
    format!("{}-{}-{}", &stamp[..4], &stamp[4..6], &stamp[6..8])
}

/// Day folders that are older than `first`, without the newest three.
pub fn expired<'e>(folders: &'e [Entry], first: &str) -> Vec<&'e Entry> {
    let mut days: Vec<&Entry> = folders.iter().filter(|e| e.meta.folder && is_day(&e.name)).collect();
    days.sort_by(|a, b| b.name.cmp(&a.name));
    days.into_iter().skip(ALWAYS).filter(|e| e.name.as_str() < first).collect()
}

fn is_day(name: &str) -> bool {
    name.len() == 10
        && name.bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() })
}

#[cfg(test)]
mod tests {
    use blance_common::Ms;

    use super::*;
    use crate::files::{Meta, Own};

    fn day(name: &str) -> Entry {
        let meta = Meta { size: 0, modified: Ms::new(0), folder: true, own: Own::FOLDER };
        Entry { path: name.into(), name: name.to_owned(), meta }
    }

    #[test]
    fn names_carry_their_time() {
        assert_eq!(stamp_of(&name("20261223T023000")), Some("20261223T023000"));
        assert_eq!(stamp_of("blance-2026.db.zst.age"), None);
        assert_eq!(stamp_of("journal-20261223T023000.jsonl.zst.age"), None);
        assert_eq!(journal_stamp_of(&journal_name("20261223T023000")), Some("20261223T023000"));
        assert_eq!(folder("20261223T023000"), "2026-12-23");
        for name in [name, journal_name, sums_name, slip_name].map(|name| name("20261223T023000")) {
            assert_eq!(stamp_in(&name), Some("20261223T023000"), "{name}");
        }
        assert_eq!(stamp_in("blance-20261223T023000/../../x"), None);
    }

    #[test]
    fn old_days_go_but_never_the_last_three() {
        let days: Vec<Entry> =
            ["2026-12-01", "2026-12-02", "2026-12-03", "2026-12-22", "2026-12-23", "notes"].map(day).to_vec();
        let gone: Vec<&str> = expired(&days, "2026-12-09").into_iter().map(|e| e.name.as_str()).collect();
        assert_eq!(gone, ["2026-12-02", "2026-12-01"]);
        assert!(expired(&days[..3], "2027-01-01").is_empty());
    }
}
