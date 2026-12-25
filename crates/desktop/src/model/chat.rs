use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use blance_common::Ms;
use blance_markdown::{Cleaner, clean};
use blance_money::Micros;

use super::{ConversationId, FileRef, MessageId, PresetId, one_line};

/// One conversation. The messages are a tree: a retry is a second answer to one question, an edit a second question at
/// the same place, and nothing that was paid for is lost.
#[derive(Clone, Debug)]
pub struct Conversation {
    pub id: ConversationId,
    pub title: String,
    pub model: String,
    pub preset: Option<PresetId>,
    pub pinned: bool,
    pub archived: bool,
    pub changed_at: Ms,
    /// The sum of its receipts. The history adds it up; an answer that ends here adds its own receipt.
    pub cost: Micros,
    /// `false`: only the head line is known, the messages are still on the disk.
    pub loaded: bool,
    /// The file can be read but not written, for example because a newer program made it.
    pub read_only: bool,
    messages: Vec<Message>,
    /// Which branch is shown where a message has more than one child. Missing: the newest.
    chosen: BTreeMap<Option<MessageId>, MessageId>,
    /// Answers whose cost arrived after they had ended, so that the same news twice counts once.
    pub(super) late: BTreeSet<MessageId>,
}

/// A question or an answer and the message it follows.
#[derive(Clone, Debug)]
pub struct Message {
    pub id: MessageId,
    pub parent: Option<MessageId>,
    pub at: Ms,
    pub said: Said,
}

/// Who said what.
#[derive(Clone, Debug)]
pub enum Said {
    /// The customer's words and files.
    Question { text: Arc<str>, files: Vec<FileRef> },
    /// The model's words and what they cost.
    Answer(Answer),
}

/// An answer, from the moment it is asked for.
#[derive(Clone, Debug)]
pub struct Answer {
    pub model: String,
    pub phase: Phase,
    /// Set aside for it while it runs. What the server said, never a guess.
    pub held: Option<Micros>,
    /// What it cost so far, as the server counts while it writes.
    pub so_far: Option<Micros>,
    pub receipt: Option<Receipt>,
    text: String,
    cleaner: Cleaner,
}

/// Where an answer is. [`Phase::Ended`] is final: nothing that arrives later changes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Sent, the server has not accepted it yet.
    Asked,
    /// Money is held, no word has arrived.
    Waiting,
    Writing,
    /// The customer pressed Stop; the server has not confirmed yet.
    Stopping,
    Ended(End),
}

/// How an answer ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    Finished,
    /// It reached its longest allowed length.
    Length,
    Stopped,
    /// The connection broke in the middle.
    Broken,
    /// The app was closed or the computer went off.
    CutOff,
    /// Not started and not charged.
    Refused(Refusal),
    /// Started or not, the server or the model's maker could not do it. Not charged.
    Failed(Failure),
}

/// Why the server did not start an answer, with the numbers it gave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The balance does not cover the most this could cost.
    Balance { balance: Micros, most: Micros },
    /// The key has spent its cap.
    Cap { cap: Micros },
    /// The key is paused, expired or stopped by us.
    KeyStopped,
    /// The conversation is longer than the model can read.
    TooLong,
    /// This model is not offered at the moment.
    ModelAway,
    /// Too many requests in a short time.
    TooFast,
    /// Anything else, in the server's own words.
    Other(String),
}

/// What went wrong after the server accepted the question.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The model's maker is busy.
    Busy,
    /// Our own server had a fault.
    Ours,
    Other(String),
}

/// What an answer cost, in the server's numbers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Receipt {
    /// Empty: the server never told it.
    pub request: String,
    /// `None`: not known yet, because the connection broke.
    pub cost: Option<Micros>,
    pub input: u64,
    pub output: u64,
    pub millis: i64,
}

/// One turn as the model reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub question: Arc<str>,
    pub files: Vec<FileRef>,
    /// `None` for the question that is asked now.
    pub answer: Option<Arc<str>>,
}

impl Answer {
    /// An answer that was just asked for.
    pub fn asked(model: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            phase: Phase::Asked,
            held: None,
            so_far: None,
            receipt: None,
            text: String::new(),
            cleaner: Cleaner::new(),
        }
    }

    /// An answer from the history. The text is made safe here, because a file is as untrusted as a stream.
    pub fn from_history(model: impl Into<String>, text: &str, end: End, receipt: Option<Receipt>) -> Self {
        Self { text: clean(text), phase: Phase::Ended(end), receipt, ..Self::asked(model) }
    }

    /// The text so far, free of escape sequences and hidden characters.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Adds what the model wrote. The only way text gets in, so nothing unclean reaches the window.
    pub(super) fn write(&mut self, piece: &str) {
        self.cleaner.push(piece, &mut self.text);
    }

    /// It is not finished yet.
    pub fn is_running(&self) -> bool {
        !matches!(self.phase, Phase::Ended(_))
    }

    /// How it ended, if it did.
    pub fn end(&self) -> Option<&End> {
        match &self.phase {
            Phase::Ended(end) => Some(end),
            _ => None,
        }
    }

    /// The final cost, if the server has said it.
    pub fn cost(&self) -> Option<Micros> {
        self.receipt.as_ref().and_then(|r| r.cost)
    }

    /// It ended but the server has not said what it cost.
    pub fn cost_unknown(&self) -> bool {
        let may_cost = matches!(self.end(), Some(End::Broken | End::CutOff | End::Stopped));
        may_cost && self.cost().is_none() && !self.cost_is_elsewhere()
    }

    /// The server never told this app the number of the request, so nobody can ask what exactly this one cost.
    pub fn cost_is_elsewhere(&self) -> bool {
        self.receipt.as_ref().is_some_and(|r| r.cost.is_none() && r.request.is_empty())
    }
}

impl Message {
    /// The answer, if this is one.
    pub fn answer(&self) -> Option<&Answer> {
        match &self.said {
            Said::Answer(answer) => Some(answer),
            Said::Question { .. } => None,
        }
    }

    /// The words, whoever said them.
    pub fn text(&self) -> &str {
        match &self.said {
            Said::Question { text, .. } => text,
            Said::Answer(answer) => answer.text(),
        }
    }
}

impl Conversation {
    /// A conversation without messages that is only in memory so far.
    pub fn new(id: ConversationId, title: String, model: String, now: Ms) -> Self {
        Self {
            id,
            title: one_line(&title),
            model: one_line(&model),
            preset: None,
            pinned: false,
            archived: false,
            changed_at: now,
            cost: Micros::ZERO,
            loaded: true,
            read_only: false,
            messages: Vec::new(),
            chosen: BTreeMap::new(),
            late: BTreeSet::new(),
        }
    }

    /// All messages of all branches, in the order they were made.
    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    /// Takes the messages of the file. What is known here already is newer than the file and stays, so a file that is
    /// read twice, or read while something was asked, never takes a question or a paid answer away.
    pub fn load(&mut self, messages: Vec<Message>) {
        let mut here: BTreeMap<MessageId, Message> = BTreeMap::new();
        let mut order = Vec::new();
        for message in self.messages.drain(..) {
            order.push(message.id.clone());
            here.insert(message.id.clone(), message);
        }
        self.messages = messages.into_iter().map(|m| here.remove(&m.id).unwrap_or(m)).collect();
        self.messages.extend(order.iter().filter_map(|id| here.remove(id)));
        self.loaded = true;
    }

    /// Forgets the messages, to give their memory back. The file still has them.
    pub fn unload(&mut self) {
        if !self.is_running() {
            self.messages = Vec::new();
            self.loaded = false;
        }
    }

    /// Adds a message and shows its branch.
    pub fn add(&mut self, message: Message) {
        self.chosen.insert(message.parent.clone(), message.id.clone());
        self.changed_at = message.at;
        self.messages.push(message);
    }

    /// Finds a message in any branch.
    pub fn message(&self, id: &MessageId) -> Option<&Message> {
        self.messages.iter().find(|m| m.id == *id)
    }

    /// Finds an answer in any branch.
    pub fn answer(&self, id: &MessageId) -> Option<&Answer> {
        self.message(id).and_then(Message::answer)
    }

    pub(super) fn answer_mut(&mut self, id: &MessageId) -> Option<&mut Answer> {
        // From the back: the answer that is being written is nearly always the last message.
        self.messages.iter_mut().rev().find(|m| m.id == *id).and_then(|m| match &mut m.said {
            Said::Answer(answer) => Some(answer),
            Said::Question { .. } => None,
        })
    }

    /// The messages from the first question to the end of the branch that is shown.
    pub fn path(&self) -> Vec<&Message> {
        let mut out: Vec<&Message> = Vec::new();
        let mut parent = None;
        while let Some(next) = self.child(parent) {
            // A damaged file could name a message its own ancestor.
            if out.len() >= self.messages.len() {
                break;
            }
            out.push(next);
            parent = Some(&next.id);
        }
        out
    }

    fn child(&self, parent: Option<&MessageId>) -> Option<&Message> {
        let children = || self.messages.iter().filter(move |m| m.parent.as_ref() == parent);
        let chosen = self.chosen.get(&parent.cloned());
        chosen.and_then(|id| children().find(|m| m.id == *id)).or_else(|| children().next_back())
    }

    /// The place of a message among those that share its parent: `(2, 3)` is the second of three.
    pub fn place(&self, message: &Message) -> (usize, usize) {
        let family = self.messages.iter().filter(|m| m.parent == message.parent);
        let at = family.clone().position(|m| m.id == message.id).unwrap_or(0);
        (at + 1, family.count())
    }

    /// Shows the branch before (`-1`) or after (`1`) this message.
    pub(super) fn turn(&mut self, id: &MessageId, by: isize) -> bool {
        let Some(parent) = self.message(id).map(|m| m.parent.clone()) else { return false };
        let family: Vec<MessageId> =
            self.messages.iter().filter(|m| m.parent == parent).map(|m| m.id.clone()).collect();
        let next = family.iter().position(|m| m == id).and_then(|at| at.checked_add_signed(by));
        let Some(next) = next.and_then(|at| family.get(at)) else { return false };
        self.chosen.insert(parent, next.clone());
        true
    }

    /// The answer that is being written in the branch that is shown.
    pub fn running(&self) -> Option<&Message> {
        self.path().into_iter().next_back().filter(|m| m.answer().is_some_and(Answer::is_running))
    }

    /// Any branch is being written.
    pub fn is_running(&self) -> bool {
        self.messages.iter().rev().any(|m| m.answer().is_some_and(Answer::is_running))
    }

    /// Ends everything that is being written, because nobody writes it any more.
    pub(super) fn break_off(&mut self) {
        for message in &mut self.messages {
            if let Said::Answer(answer) = &mut message.said
                && answer.is_running()
            {
                answer.phase = Phase::Ended(End::Broken);
            }
        }
    }

    /// The last answer that is shown.
    pub fn last_answer(&self) -> Option<&Message> {
        self.path().into_iter().rev().find(|m| m.answer().is_some())
    }

    /// The last question that is shown.
    pub fn last_question(&self) -> Option<&Message> {
        self.path().into_iter().rev().find(|m| m.answer().is_none())
    }

    /// The turns the model must read for the question `last`: every question of its branch with its answer.
    /// Questions that never got a word back are left out, so the model does not see them as ignored.
    pub fn parts_up_to(&self, last: &MessageId) -> Vec<Part> {
        let mut line = Vec::new();
        let mut at = self.message(last);
        while let Some(message) = at {
            line.push(message);
            if line.len() > self.messages.len() {
                break;
            }
            at = message.parent.as_ref().and_then(|p| self.message(p));
        }
        line.reverse();
        let mut out: Vec<Part> = Vec::new();
        for message in line {
            match &message.said {
                Said::Question { text, files } => {
                    if out.last().is_some_and(|p| p.answer.is_none()) {
                        out.pop();
                    }
                    out.push(Part { question: text.clone(), files: files.clone(), answer: None });
                }
                Said::Answer(answer) => {
                    if let Some(part) = out.last_mut().filter(|_| !answer.text().is_empty()) {
                        part.answer = Some(answer.text().into());
                    }
                }
            }
        }
        out
    }
}

/// A name for a new conversation: the first line of the question, cut at a word.
pub fn title_from(question: &str, or: &str) -> String {
    const LONGEST: usize = 48;
    let line = question.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or(or);
    let line = clean(line);
    if line.chars().count() <= LONGEST {
        return line;
    }
    let cut: String = line.chars().take(LONGEST).collect();
    let word = cut.rfind(' ').filter(|at| *at > LONGEST / 2).map_or(cut.as_str(), |at| &cut[..at]);
    format!("{}\u{2026}", word.trim_end_matches([',', '.', ':', ';', ' ']))
}
