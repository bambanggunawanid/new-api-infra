use std::collections::{HashMap, HashSet};
use std::fmt;

use blance_common::{Id, Ms, Req};
use blance_markdown::clean;
use blance_money::{MAX_AMOUNT, Micros};

use super::line::{Line, Parsed};
use super::{FileRef, Meta, safe_title};
use crate::ask::Lost;
use crate::text::short_line;

/// The names of endings that are not the model's own (`end_turn`, `max_tokens`, `refusal` …).
pub mod stop {
    /// The customer pressed Stop.
    pub const STOPPED: &str = "stopped";
    /// The connection broke.
    pub const BROKEN: &str = "broken";
    /// The program was closed or the computer went off.
    pub const CUT_OFF: &str = "cut_off";
    /// The server did not start it. Not charged.
    pub const REFUSED: &str = "refused";
    /// The server or the model's maker could not do it.
    pub const FAILED: &str = "failed";
}

/// Why a conversation can be read but not written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadOnly {
    Newer,
    /// Repairing it by guessing could destroy more.
    Damaged {
        line: usize,
    },
}

impl fmt::Display for ReadOnly {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Newer => {
                f.write_str("A newer version of the program made this conversation. It can be read, not continued.")
            }
            Self::Damaged { line } => {
                write!(f, "Line {line} of this conversation is damaged. It can be read, not continued.")
            }
        }
    }
}

/// One conversation. Its messages are a tree: a retry is a second answer to one question, an edit a second question in the
/// same place. Nothing that was paid for is lost.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conversation {
    pub id: String,
    pub at: Ms,
    pub meta: Meta,
    /// In the order in which they were written.
    pub messages: Vec<Message>,
    pub read_only: Option<ReadOnly>,
}

/// A question or an answer, and the message it follows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub id: String,
    pub parent: Option<String>,
    pub at: Ms,
    /// Free of escape sequences: a file is as untrusted as a stream.
    pub text: String,
    pub said: Said,
}

/// Who said it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    Question { files: Vec<FileRef> },
    Answer { model: String, request: Option<Id<Req>>, end: Option<End> },
}

/// How an answer ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct End {
    /// The model's own reason, or one of [`stop`].
    pub stop: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// `None`: not known yet.
    pub cost: Option<Micros>,
    pub millis: Option<i64>,
}

/// An answer that is not settled: the program ended while it was written, or its cost is still unknown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenAnswer {
    pub id: String,
    pub model: String,
    pub at: Ms,
    pub request: Option<Id<Req>>,
    /// It has no end at all. Another program may still be writing it: [`super::History::is_busy`].
    pub unfinished: bool,
}

impl OpenAnswer {
    /// To ask the server what it cost: [`crate::ask::cost_of`].
    pub fn lost(&self) -> Lost {
        Lost::remembered(self.model.clone(), self.at, self.request)
    }
}

impl Conversation {
    pub(super) fn build(id: &str, parsed: &Parsed) -> Self {
        let mut all = Self {
            id: id.to_owned(),
            at: Ms::default(),
            meta: Meta::default(),
            messages: Vec::new(),
            read_only: parsed.read_only,
        };
        let mut places: HashMap<String, usize> = HashMap::new();
        for line in parsed.lines.iter().filter_map(|(_, line)| line.as_ref()) {
            all.add(line, &mut places);
        }
        all
    }

    /// Adds lines that were just written.
    pub(super) fn take(&mut self, lines: &[Line]) {
        let mut places = self.messages.iter().enumerate().map(|(at, m)| (m.id.clone(), at)).collect();
        for line in lines {
            self.add(line, &mut places);
        }
    }

    fn add(&mut self, line: &Line, places: &mut HashMap<String, usize>) {
        let message = match line {
            Line::Head { at, .. } => {
                self.at = *at;
                return;
            }
            Line::Meta(meta) => {
                self.meta = Meta {
                    title: safe_title(&meta.title),
                    model: short_line(&meta.model, 100),
                    preset: meta.preset.as_deref().map(|preset| short_line(preset, 100)),
                    ..*meta
                };
                return;
            }
            Line::User { id, at, text, files, parent } => Message {
                id: id.clone(),
                // An older file has no parents: a question follows what stands before it.
                parent: match parent.as_deref() {
                    Some("") => None,
                    Some(parent) => Some(parent.to_owned()),
                    None => self.messages.last().map(|m| m.id.clone()),
                },
                at: *at,
                text: clean(text),
                said: Said::Question { files: files.iter().map(FileRef::cleaned).collect() },
            },
            Line::Started { id, parent, model, at } => Message {
                id: id.clone(),
                parent: Some(parent.clone()),
                at: *at,
                text: String::new(),
                said: Said::Answer { model: short_line(model, 100), request: None, end: None },
            },
            Line::Request { id, request } => {
                if let Some(Said::Answer { request: place, .. }) = self.said(id, places) {
                    *place = request.parse().ok();
                }
                return;
            }
            Line::Part { id, text } => {
                if let Some(at) = places.get(id) {
                    self.messages[*at].text = clean(text);
                }
                return;
            }
            Line::Done { id, stop, input, output, cost_idr_micro, request, millis } => {
                if let Some(Said::Answer { request: number, end, .. }) = self.said(id, places) {
                    *number = request.as_deref().and_then(|r| r.parse().ok()).or(*number);
                    *end = Some(End {
                        stop: short_line(stop, 60),
                        input_tokens: *input,
                        output_tokens: *output,
                        // No request costs so much or less than nothing: the file is wrong and the cost not known.
                        cost: cost_idr_micro.filter(|cost| (Micros::ZERO..=MAX_AMOUNT).contains(cost)),
                        millis: *millis,
                    });
                }
                return;
            }
        };
        match places.get(&message.id) {
            Some(at) => self.messages[*at] = message,
            None => {
                places.insert(message.id.clone(), self.messages.len());
                self.messages.push(message);
            }
        }
    }

    fn said(&mut self, id: &str, places: &HashMap<String, usize>) -> Option<&mut Said> {
        places.get(id).map(|at| &mut self.messages[*at].said)
    }

    pub fn message(&self, id: &str) -> Option<&Message> {
        self.messages.iter().find(|m| m.id == id)
    }

    /// The messages from the beginning to `last`, or to the newest one: what is shown, and what a model is told.
    pub fn branch(&self, last: Option<&str>) -> Vec<&Message> {
        let by_id: HashMap<&str, &Message> = self.messages.iter().map(|m| (m.id.as_str(), m)).collect();
        let mut next = match last {
            Some(id) => by_id.get(id).copied(),
            None => self.messages.last(),
        };
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        while let Some(message) = next {
            // A damaged file could lead in a circle.
            if !seen.insert(message.id.as_str()) {
                break;
            }
            out.push(message);
            next = message.parent.as_deref().and_then(|parent| by_id.get(parent).copied());
        }
        out.reverse();
        out
    }

    /// Everything it has cost so far, retries included.
    pub fn cost(&self) -> Micros {
        let costs = self.messages.iter().filter_map(Message::end).filter_map(|end| end.cost);
        // A file from outside can hold any number of costs.
        costs.fold(Micros::ZERO, Micros::saturating_add)
    }

    /// The last time something was said.
    pub fn changed_at(&self) -> Ms {
        self.messages.iter().map(|m| m.at).max().unwrap_or(self.at)
    }

    /// Answers whose end or cost is missing.
    pub fn open_answers(&self) -> Vec<OpenAnswer> {
        let open = |message: &Message| match &message.said {
            Said::Answer { model, request, end } if end.as_ref().is_none_or(|e| e.cost.is_none()) => Some(OpenAnswer {
                id: message.id.clone(),
                model: model.clone(),
                at: message.at,
                request: *request,
                unfinished: end.is_none(),
            }),
            _ => None,
        };
        self.messages.iter().filter_map(open).collect()
    }
}

impl Message {
    pub const fn is_answer(&self) -> bool {
        matches!(self.said, Said::Answer { .. })
    }

    pub const fn end(&self) -> Option<&End> {
        match &self.said {
            Said::Answer { end, .. } => end.as_ref(),
            Said::Question { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::line::{parse, sample, write};
    use super::*;

    fn build(lines: &[Line]) -> Conversation {
        let raw: Vec<u8> = lines.iter().flat_map(|l| write(l).unwrap()).collect();
        Conversation::build("c1", &parse(&raw, false))
    }

    fn user(id: &str, parent: Option<&str>) -> Line {
        Line::User { id: id.into(), at: Ms::new(1), text: id.into(), files: vec![], parent: parent.map(Into::into) }
    }

    fn started(id: &str, parent: &str) -> Line {
        Line::Started { id: id.into(), parent: parent.into(), model: "m".into(), at: Ms::new(2) }
    }

    fn ids(messages: &[&Message]) -> Vec<String> {
        messages.iter().map(|m| m.id.clone()).collect()
    }

    #[test]
    fn a_conversation_is_put_together() {
        let all = build(&sample());
        assert_eq!((all.meta.title.as_str(), all.messages.len()), ("Retry policy", 2));
        assert_eq!(all.messages[1].text, "Gunakan backoff");
        assert_eq!(all.cost(), Micros::rupiah(412));
        assert_eq!(all.changed_at(), Ms::new(1_798_009_202_000));
        assert!(all.open_answers().is_empty());
        let end = all.messages[1].end().unwrap();
        assert_eq!((end.stop.as_str(), end.output_tokens, end.millis), ("end_turn", 388, Some(3100)));
    }

    #[test]
    fn a_retry_and_an_edit_are_branches() {
        let head = Line::Head { v: 1, id: "c1".into(), at: Ms::new(0) };
        let lines = [
            head,
            user("u1", None),
            started("a1", "u1"),
            user("u2", Some("a1")),
            started("a2", "u2"),
            started("a2b", "u2"),
            user("u2x", Some("a1")),
        ];
        let all = build(&lines);
        assert_eq!(ids(&all.branch(None)), ["u1", "a1", "u2x"]);
        assert_eq!(ids(&all.branch(Some("a2b"))), ["u1", "a1", "u2", "a2b"]);
        assert!(all.branch(Some("no")).is_empty());
        assert_eq!(all.open_answers().len(), 3);
        assert!(all.open_answers()[0].unfinished);
    }

    #[test]
    fn a_circle_ends_and_texts_are_clean() {
        let head = Line::Head { v: 1, id: "c1".into(), at: Ms::new(0) };
        let part = Line::Part { id: "a".into(), text: "x\u{1b}]52;c;ZXZpbA==\u{7}y".into() };
        let meta = Line::Meta(Meta { title: "\u{1b}[2Jt\nu".into(), ..Meta::default() });
        let all = build(&[head, user("u", Some("a")), started("a", "u"), part, meta]);
        assert_eq!(all.branch(None).len(), 2);
        assert_eq!((all.messages[1].text.as_str(), all.meta.title.as_str()), ("xy", "t u"));
    }

    #[test]
    fn a_cost_that_is_found_later_replaces_the_missing_one() {
        let mut lines = sample();
        let done = |cost| Line::Done {
            id: "a1".into(),
            stop: stop::BROKEN.into(),
            input: 0,
            output: 0,
            cost_idr_micro: cost,
            request: None,
            millis: None,
        };
        lines.pop();
        lines.push(done(None));
        let open = build(&lines).open_answers();
        assert_eq!(open[0].request.unwrap().to_string(), "req_0a1B2c3D4e5F6g7H");
        assert!(!open[0].unfinished && open[0].lost().may_be_charged());
        lines.push(done(Some(Micros::rupiah(3))));
        assert!(build(&lines).open_answers().is_empty());
    }
}
