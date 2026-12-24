//! Conversations. They are nowhere but here: 24 hours after the last message, with `/new`, or when the program ends, they
//! are gone.

use std::time::Duration;

use blance_client::ask::{Role, Turn};
use blance_common::{Id, Ms, Tgl};

use crate::bounded::Recent;

const LIFE: Duration = Duration::from_secs(24 * 3_600);
const MOST_PEOPLE: usize = 2_000;
/// Questions and answers that go along with the next question.
const MOST_TURNS: usize = 20;
/// About 24.000 tokens: a token is hardly ever shorter than three bytes.
const LONGEST: usize = 72_000;
/// All conversations together.
const MOST_BYTES: usize = 48 << 20;

struct Talk {
    /// Changes with `/new`, so that an answer that is still being written does not bring the old conversation back.
    number: u64,
    /// It belongs to one account. The same person may be connected to another one tomorrow, and that one must neither see it
    /// nor pay for it.
    link: Id<Tgl>,
    turns: Vec<Turn>,
    /// Which draft the last answer was.
    last: Option<i64>,
}

/// A question that was answered, on its way into the memory.
pub(super) struct Answered {
    /// Of the conversation, as [`Memory::open`] gave it.
    pub number: u64,
    pub draft: i64,
    pub question: String,
    pub answer: String,
}

pub(super) struct Memory {
    talks: Recent<Talk>,
    bytes: usize,
    next: u64,
}

impl Default for Memory {
    fn default() -> Self {
        Self { talks: Recent::new(MOST_PEOPLE, LIFE), bytes: 0, next: 1 }
    }
}

fn size(turns: &[Turn]) -> usize {
    turns.iter().map(|turn| turn.text.len()).sum()
}

impl Memory {
    /// The conversation so far, and its number. A new one begins when there is none.
    pub(super) fn open(&mut self, person: i64, link: Id<Tgl>, now: Ms) -> (u64, Vec<Turn>) {
        if let Some(talk) = self.talks.get(person, now).filter(|talk| talk.link == link) {
            return (talk.number, talk.turns.clone());
        }
        self.next += 1;
        self.talks.put(person, Talk { number: self.next, link, turns: Vec::new(), last: None }, now);
        (self.next, Vec::new())
    }

    /// The last answer, if it is this draft and nobody has forgotten it.
    pub(super) fn answer(&mut self, person: i64, link: Id<Tgl>, draft: i64, now: Ms) -> Option<String> {
        let talk = self.talks.get(person, now).filter(|talk| talk.link == link && talk.last == Some(draft))?;
        talk.turns.last().map(|turn| turn.text.clone())
    }

    /// Adds a question with its answer, if the conversation is still the same one.
    pub(super) fn add(&mut self, person: i64, answered: Answered, now: Ms) {
        if self.talks.get(person, now).is_none_or(|talk| talk.number != answered.number) {
            return;
        }
        let Some(mut talk) = self.talks.remove(person) else { return };
        talk.turns.extend([Turn::user(answered.question), Turn::assistant(answered.answer)]);
        talk.last = Some(answered.draft);
        // Always whole pairs, so that a conversation begins with a question.
        while talk.turns.len() > MOST_TURNS || (talk.turns.len() > 2 && size(&talk.turns) > LONGEST) {
            talk.turns.drain(..2);
        }
        if let [question, answer] = talk.turns.as_mut_slice() {
            for turn in [question, answer] {
                shorten(&mut turn.text, LONGEST / 2);
            }
        }
        self.talks.put(person, talk, now);
        self.bytes = self.talks.values().map(|talk| size(&talk.turns)).sum();
        while self.bytes > MOST_BYTES && self.talks.remove_oldest() {
            self.bytes = self.talks.values().map(|talk| size(&talk.turns)).sum();
        }
    }

    pub(super) fn forget(&mut self, person: i64) {
        self.talks.remove(person);
    }
}

/// Keeps the beginning, whole letters only.
fn shorten(text: &mut String, most: usize) {
    if text.len() > most {
        let mut end = most;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push('…');
    }
}

/// The turns to send: what was said, then the new question. The format wants the two sides in turn.
pub(super) fn with_question(mut turns: Vec<Turn>, question: Turn) -> Vec<Turn> {
    while turns.first().is_some_and(|turn| turn.role == Role::Assistant) {
        turns.remove(0);
    }
    turns.push(question);
    turns
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: Ms = Ms::new(1_798_009_200_000);

    fn said(number: u64, question: impl Into<String>, answer: impl Into<String>) -> Answered {
        Answered { number, draft: 5, question: question.into(), answer: answer.into() }
    }

    #[test]
    fn a_conversation_ends_after_24_hours_of_silence_or_when_it_is_forgotten() {
        let (mut memory, link) = (Memory::default(), Id::random());
        let (number, turns) = memory.open(7, link, NOW);
        assert!(turns.is_empty());
        memory.add(7, said(number, "q", "a"), NOW);
        let later = NOW.plus(LIFE).minus(Duration::from_secs(1));
        assert_eq!(memory.open(7, link, later).1.len(), 2);
        memory.add(7, said(number, "q2", "a2"), later);
        assert_eq!(memory.open(7, link, later.plus(LIFE).minus(Duration::from_secs(1))).1.len(), 4);
        assert!(memory.open(7, link, later.plus(LIFE)).1.is_empty());

        let (number, _) = memory.open(8, link, NOW);
        memory.forget(8);
        memory.add(8, said(number, "late", "answer"), NOW);
        assert!(memory.open(8, link, NOW).1.is_empty(), "an answer that was still being written is not kept");
    }

    #[test]
    fn a_conversation_and_its_last_answer_belong_to_one_link() {
        let (mut memory, ann, bob) = (Memory::default(), Id::random(), Id::random());
        let (number, _) = memory.open(7, ann, NOW);
        memory.add(7, said(number, "q", "a"), NOW);
        assert_eq!(memory.answer(7, ann, 5, NOW).as_deref(), Some("a"));
        assert_eq!((memory.answer(7, ann, 4, NOW), memory.answer(7, bob, 5, NOW)), (None, None));
        assert!(memory.open(7, bob, NOW).1.is_empty());
        memory.add(7, said(number, "late", "for ann"), NOW);
        assert!(memory.open(7, bob, NOW).1.is_empty() && memory.open(7, ann, NOW).1.is_empty());
    }

    #[test]
    fn a_conversation_has_a_largest_size_and_begins_with_a_question() {
        let (mut memory, link) = (Memory::default(), Id::random());
        let (number, _) = memory.open(7, link, NOW);
        for n in 0..30 {
            memory.add(7, said(number, format!("q{n}"), format!("a{n}")), NOW);
        }
        let turns = memory.open(7, link, NOW).1;
        assert_eq!((turns.len(), turns[0].text.as_str(), turns[0].role), (MOST_TURNS, "q20", Role::User));
        memory.add(7, said(number, "ü".repeat(100_000), "b".repeat(70_000)), NOW);
        let turns = memory.open(7, link, NOW).1;
        assert!(turns.len() == 2 && size(&turns) <= LONGEST + 8, "{}", size(&turns));
        let sent = with_question(turns, Turn::user("next"));
        assert_eq!((sent.len(), sent[2].text.as_str()), (3, "next"));
    }

    #[test]
    fn all_conversations_together_have_a_largest_size() {
        let (mut memory, link) = (Memory::default(), Id::random());
        for person in 0..900 {
            let (number, _) = memory.open(person, link, NOW);
            memory.add(person, said(number, "x".repeat(LONGEST / 2), "y".repeat(LONGEST / 2)), NOW);
        }
        assert!(memory.bytes <= MOST_BYTES);
        let (number, _) = memory.open(899, link, NOW);
        memory.add(899, said(number, "still", "works"), NOW);
        assert!(memory.open(899, link, NOW).1.last().is_some_and(|turn| turn.text == "works"));
    }
}
