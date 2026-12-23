use std::ops::Range;

use blance_common::Ms;
use blance_money::Micros;
use serde::{Deserialize, Serialize};

use super::{FileRef, ReadOnly, is_id};

/// The version of the format that this program writes.
pub(super) const VERSION: u32 = 1;

/// The head of a conversation. The last line of this kind counts, so a new name is only one more line.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meta {
    pub title: String,
    pub model: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub archived: bool,
    /// The preset of the desktop app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
}

/// One line of a conversation file. `t` is always the first field, which lets a reader pass over long lines quickly.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Line {
    /// Always the first line.
    Head {
        v: u32,
        id: String,
        at: Ms,
    },
    Meta(Meta),
    User {
        id: String,
        at: Ms,
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<FileRef>,
        /// The answer it follows, empty at the start. Missing in files of a simpler program: it follows the message before
        /// it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<String>,
    },
    /// Written before the request leaves, so that a crash leaves a trace. A retry is a second one with the same parent.
    Started {
        id: String,
        parent: String,
        model: String,
        at: Ms,
    },
    /// The server has given the request a number. With it the cost can be found after a crash.
    Request {
        id: String,
        request: String,
    },
    /// The text so far: at most once a second, and once at the end.
    Part {
        id: String,
        text: String,
    },
    /// The last one counts: a cost that was found later comes as a second line.
    Done {
        id: String,
        stop: String,
        input: u64,
        output: u64,
        /// `None`: not known yet.
        cost_idr_micro: Option<Micros>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        millis: Option<i64>,
    },
}

impl Line {
    /// Ids reach callers as they are, so they must be ids and not some other text.
    fn has_plain_ids(&self) -> bool {
        match self {
            Self::Head { .. } | Self::Meta(_) => true,
            Self::User { id, parent, .. } => is_id(id) && parent.as_deref().is_none_or(|p| p.is_empty() || is_id(p)),
            Self::Started { id, parent, .. } => is_id(id) && is_id(parent),
            Self::Request { id, .. } | Self::Part { id, .. } | Self::Done { id, .. } => is_id(id),
        }
    }
}

/// The names in [`Line`]. A line with one of them that cannot be read is damaged; any other name is from a newer program.
const KNOWN: [&str; 7] = ["head", "meta", "user", "started", "request", "part", "done"];

/// What a file holds.
#[derive(Debug, Default)]
pub(super) struct Parsed {
    /// Every whole line with its place. `None`: kept, but not understood.
    pub lines: Vec<(Range<usize>, Option<Line>)>,
    /// Up to here the lines are whole. What follows was cut by a crash or is being written right now.
    pub whole: usize,
    pub read_only: Option<ReadOnly>,
}

/// Reads a file. `skim` passes over the texts of answers, which is much faster for a list.
pub(super) fn parse(raw: &[u8], skim: bool) -> Parsed {
    let mut parsed = Parsed::default();
    let mut from = 0;
    for piece in raw.split_inclusive(|b| *b == b'\n') {
        let place = from..from + piece.len();
        from = place.end;
        let Some(text) = piece.strip_suffix(b"\n") else { break };
        parsed.whole = place.end;
        if skim && text.starts_with(br#"{"t":"part""#) {
            continue;
        }
        let line = match serde_json::from_slice::<Line>(text) {
            Ok(line) if line.has_plain_ids() => Some(line),
            Err(_) if is_newer(text) => None,
            Ok(_) | Err(_) => {
                parsed.read_only.get_or_insert(ReadOnly::Damaged { line: parsed.lines.len() + 1 });
                None
            }
        };
        match (&line, parsed.lines.len()) {
            (Some(Line::Head { v, .. }), 0) if *v > VERSION => parsed.read_only = Some(ReadOnly::Newer),
            (Some(Line::Head { .. }), 0) => {}
            (_, 0) => parsed.read_only = Some(ReadOnly::Damaged { line: 1 }),
            _ => {}
        }
        parsed.lines.push((place, line));
    }
    parsed
}

fn is_newer(text: &[u8]) -> bool {
    #[derive(Deserialize)]
    struct Tag {
        t: String,
    }
    text.trim_ascii().is_empty() || serde_json::from_slice::<Tag>(text).is_ok_and(|tag| !KNOWN.contains(&&*tag.t))
}

/// The line as it stands in the file.
pub(super) fn write(line: &Line) -> std::io::Result<Vec<u8>> {
    let mut raw = serde_json::to_vec(line)?;
    raw.push(b'\n');
    Ok(raw)
}

#[cfg(test)]
pub(super) fn sample() -> Vec<Line> {
    let at = |second: i64| Ms::new(1_798_009_200_000 + second * 1000);
    vec![
        Line::Head { v: 1, id: "c1".into(), at: at(0) },
        Line::Meta(Meta { title: "Retry policy".into(), model: "m".into(), ..Meta::default() }),
        Line::User {
            id: "u1".into(),
            at: at(1),
            text: "halo \"dunia\"\nbaris dua 🙂".into(),
            files: vec![],
            parent: None,
        },
        Line::Started { id: "a1".into(), parent: "u1".into(), model: "m".into(), at: at(2) },
        Line::Request { id: "a1".into(), request: "req_0a1B2c3D4e5F6g7H".into() },
        Line::Part { id: "a1".into(), text: "Gunakan".into() },
        Line::Part { id: "a1".into(), text: "Gunakan backoff".into() },
        Line::Done {
            id: "a1".into(),
            stop: "end_turn".into(),
            input: 1204,
            output: 388,
            cost_idr_micro: Some(Micros::rupiah(412)),
            request: Some("req_0a1B2c3D4e5F6g7H".into()),
            millis: Some(3100),
        },
    ]
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn raw(lines: &[Line]) -> Vec<u8> {
        lines.iter().flat_map(|line| write(line).unwrap()).collect()
    }

    fn known(parsed: &Parsed) -> Vec<Line> {
        parsed.lines.iter().filter_map(|(_, line)| line.clone()).collect()
    }

    #[test]
    fn a_cut_at_any_byte_loses_at_most_the_last_line() {
        let file = raw(&sample());
        for cut in 0..=file.len() {
            let whole = file[..cut].iter().filter(|b| **b == b'\n').count();
            let parsed = parse(&file[..cut], false);
            assert_eq!(known(&parsed), sample()[..whole]);
            assert_eq!(parsed.read_only, None);
            assert!(parsed.whole <= cut && !file[parsed.whole..cut].contains(&b'\n'));
        }
    }

    #[test]
    fn the_documented_form_is_read() {
        let text = concat!(
            "{\"t\":\"head\",\"v\":1,\"id\":\"c1\",\"at\":\"2026-12-23T07:00:00Z\"}\n",
            "{\"t\":\"meta\",\"title\":\"A\",\"model\":\"m\",\"pinned\":false,\"archived\":false}\n",
            "{\"t\":\"user\",\"id\":\"u1\",\"at\":\"2026-12-23T07:00:01Z\",\"text\":\"x\"}\n",
            "{\"t\":\"done\",\"id\":\"a1\",\"stop\":\"end_turn\",\"input\":1,\"output\":2,\"cost_idr_micro\":null,\"request\":\"req_1\"}\n",
        );
        let parsed = parse(text.as_bytes(), false);
        assert_eq!((known(&parsed).len(), parsed.read_only), (4, None));
        for line in sample() {
            assert!(write(&line).unwrap().starts_with(b"{\"t\":\""), "{line:?}");
        }
    }

    #[test]
    fn a_newer_line_is_kept_and_a_damaged_one_locks_the_file() {
        let mut file = raw(&sample()[..2]);
        file.extend(b"{\"t\":\"mood\",\"value\":[1,2]}\n\n");
        let parsed = parse(&file, false);
        assert_eq!((parsed.lines.len(), parsed.read_only), (4, None));
        let odd_id = "{\"t\":\"part\",\"id\":\"a b\",\"text\":\"\"}\n";
        for bad in [odd_id, "{\"t\":\"user\"}\n", "nonsense\n", "[]\n", "\u{0}\n"] {
            let mut file = file.clone();
            file.extend(bad.as_bytes());
            assert_eq!(parse(&file, false).read_only, Some(ReadOnly::Damaged { line: 5 }), "{bad}");
        }
    }

    #[test]
    fn a_file_without_a_head_or_from_the_future_is_not_written() {
        assert_eq!(parse(&raw(&sample()[1..]), false).read_only, Some(ReadOnly::Damaged { line: 1 }));
        let future = raw(&[Line::Head { v: 2, id: "c".into(), at: Ms::new(0) }]);
        assert_eq!(parse(&future, false).read_only, Some(ReadOnly::Newer));
    }

    #[test]
    fn skimming_gives_the_same_without_the_texts() {
        let file = raw(&sample());
        let all = known(&parse(&file, false));
        let without: Vec<Line> = all.into_iter().filter(|l| !matches!(l, Line::Part { .. })).collect();
        assert_eq!(known(&parse(&file, true)), without);
    }

    proptest! {
        #[test]
        fn random_bytes_do_no_harm(raw in proptest::collection::vec(any::<u8>(), 0..400), skim: bool) {
            let parsed = parse(&raw, skim);
            prop_assert!(parsed.whole <= raw.len());
        }
    }
}
