use std::time::Duration;

use blance_common::Id;
use blance_money::Micros;
use blance_shapes::{Endpoint, KeyState, RequestRow, RequestState};

use super::{Demo, LONGEST, answers, sample};
use crate::engine::{Ask, Event};
use crate::model::{ConversationId, End, Failure, MessageId, Receipt, Refusal, Session};

/// Letters the demo writes at once, and the pause between.
const PIECE: usize = 11;
const PACE: Duration = Duration::from_millis(22);
/// How often the cost so far is told.
const COUNTS: usize = 24;

/// An answer that is being written.
pub(super) struct Writing {
    conversation: ConversationId,
    answer: MessageId,
    model: String,
    pieces: Vec<String>,
    /// The piece that comes next, and when.
    at: usize,
    next: Duration,
    began: Duration,
    input: u64,
    held: Micros,
    breaks_at: Option<usize>,
    request: RequestRow,
}

/// About four letters are one token.
fn tokens(letters: usize) -> u64 {
    (letters as u64).div_ceil(4)
}

fn input_of(ask: &Ask) -> u64 {
    let words: usize =
        ask.parts.iter().map(|p| p.question.len() + p.answer.as_ref().map_or(0, |a| a.len())).sum::<usize>()
            + ask.instructions.len();
    let files: u64 = ask.parts.iter().flat_map(|p| &p.files).map(|f| (f.bytes / 90).clamp(40, 1_600)).sum();
    tokens(words) + files + 12
}

fn cost(model: &str, input: u64, output: u64) -> Micros {
    let models = sample::models();
    let price = models.iter().find(|m| m.id == model).map(|m| m.price).unwrap_or_default();
    Micros::of_tokens(input, price.input_idr_per_mtok) + Micros::of_tokens(output, price.output_idr_per_mtok)
}

/// The most a question could cost.
pub(super) fn most(ask: &Ask) -> Micros {
    cost(&ask.meta.model, input_of(ask), ask.longest.unwrap_or(LONGEST))
}

impl Demo {
    pub(super) fn send(&mut self, now: Duration, ask: Ask) {
        let question = ask.parts.last().map(|p| p.question.to_string()).unwrap_or_default();
        let (conversation, answer) = (ask.meta.conversation.clone(), ask.answer.clone());
        let held = most(&ask);
        let soon = now + Duration::from_millis(220);
        let end = |end| Event::Ended { conversation: conversation.clone(), answer: answer.clone(), end, receipt: None };
        match question.as_str() {
            "demo offline" => self.at(now, Event::Online(false)),
            "demo signed out" => self.at(now, Event::Session(Session::Ended)),
            _ => {}
        }
        // Only the first try is refused: a shorter answer fits.
        if question.contains("demo balance") && ask.longest.is_none() {
            let (balance, most) = (Micros::rupiah(1_200), Micros::rupiah(1_900));
            self.at(soon, end(End::Refused(Refusal::Balance { balance, most })));
            // The page must say the same as the refusal.
            self.balance = balance;
            return self.balance_now(soon);
        }
        let own = self.own_key();
        if question.contains("demo cap") {
            if let Some(key) = self.keys.iter_mut().find(|k| k.id == own) {
                key.state = KeyState::AtCap;
                key.spent_idr_micro = key.cap_idr_micro;
                key.left_idr_micro = Micros::ZERO;
                key.version += 1;
                let (key, cap) = (Box::new(key.clone()), key.cap_idr_micro);
                self.at(soon, end(End::Refused(Refusal::Cap { cap })));
                self.at(soon, Event::Key(key));
            }
            return;
        }
        if question.contains("demo busy") {
            return self.at(soon, end(End::Failed(Failure::Busy)));
        }
        let text = answers::answer(&question);
        let letters: Vec<char> = text.chars().collect();
        let pieces: Vec<String> = letters.chunks(PIECE).map(|c| c.iter().collect()).collect();
        self.made += 1;
        let request = RequestRow {
            id: format!("req_Demo{:012}", self.made).parse().unwrap_or_else(|_| Id::random()),
            at: self.clock(now),
            key_id: own,
            key_name: "This computer".to_owned(),
            model: ask.meta.model.clone(),
            endpoint: Endpoint::Messages,
            streamed: true,
            state: RequestState::Running,
            http_status: None,
            error_code: None,
            input_tokens: input_of(&ask),
            cached_tokens: 0,
            output_tokens: 0,
            cost_idr_micro: held,
            held_idr_micro: held,
            first_token_ms: None,
            total_ms: None,
            estimated: false,
        };
        self.at(now + Duration::from_millis(120), Event::Held { conversation, answer, amount: held });
        self.at(now + Duration::from_millis(120), Event::Request(Box::new(request.clone())));
        let input = request.input_tokens;
        self.writing.push(Writing {
            conversation: ask.meta.conversation,
            answer: ask.answer,
            model: ask.meta.model,
            breaks_at: question.contains("demo broken").then_some(pieces.len() / 3),
            pieces,
            at: 0,
            next: now + Duration::from_millis(700),
            began: now,
            input,
            held,
            request,
        });
        self.balance_now(now + Duration::from_millis(120));
    }

    /// Writes what every running answer has said by now.
    pub(super) fn write(&mut self, now: Duration) {
        let mut done = Vec::new();
        for (index, w) in self.writing.iter_mut().enumerate() {
            while w.next <= now {
                if w.breaks_at == Some(w.at) || w.at == w.pieces.len() {
                    done.push(index);
                    break;
                }
                if let Some(piece) = w.pieces.get(w.at) {
                    self.joiner.push(&w.conversation, &w.answer, piece);
                }
                w.at += 1;
                w.next += PACE;
                if w.at.is_multiple_of(COUNTS) {
                    let cost = cost(&w.model, w.input, tokens(w.at * PIECE));
                    let (conversation, answer) = (w.conversation.clone(), w.answer.clone());
                    self.out.push_back((now, Event::SoFar { conversation, answer, cost }));
                }
            }
        }
        for index in done.into_iter().rev() {
            let w = self.writing.remove(index);
            let end = if w.breaks_at.is_some() { End::Broken } else { End::Finished };
            self.settle(now, w, end);
        }
        // `out` must stay in order for `due`.
        self.out.make_contiguous().sort_by_key(|(due, _)| *due);
    }

    pub(super) fn next_word(&self) -> Option<Duration> {
        self.writing.iter().map(|w| w.next).min()
    }

    pub(super) fn stop(&mut self, now: Duration, answer: &MessageId) {
        if let Some(index) = self.writing.iter().position(|w| w.answer == *answer) {
            let w = self.writing.remove(index);
            self.settle(now, w, End::Stopped);
        }
    }

    fn settle(&mut self, now: Duration, w: Writing, end: End) {
        if let Some((conversation, piece)) = self.joiner.finish(&w.answer) {
            self.at(now, Event::Text { conversation, answer: w.answer.clone(), piece });
        }
        let output = tokens(w.at * PIECE).max(1);
        let cost = cost(&w.model, w.input, output);
        let millis = i64::try_from((now - w.began).as_millis()).unwrap_or(0);
        let receipt = Receipt { request: w.request.id.to_string(), cost: Some(cost), input: w.input, output, millis };
        let state = if end == End::Stopped { RequestState::Stopped } else { RequestState::Ok };
        let receipt = (end != End::Broken).then_some(receipt);
        self.at(now, Event::Ended { conversation: w.conversation, answer: w.answer, end, receipt });
        let row = RequestRow {
            state,
            output_tokens: output,
            cost_idr_micro: cost,
            held_idr_micro: Micros::ZERO,
            http_status: Some(200),
            first_token_ms: Some(480),
            total_ms: Some(millis),
            ..w.request
        };
        self.requests.insert(0, row.clone());
        self.at(now, Event::Request(Box::new(row)));
        self.balance = self.balance.minus_or_zero(cost);
        let own = self.own_key();
        if let Some(key) = self.keys.iter_mut().find(|k| k.id == own) {
            key.spent_idr_micro += cost;
            key.left_idr_micro = key.cap_idr_micro.minus_or_zero(key.spent_idr_micro);
            key.version += 1;
            let key = key.clone();
            self.at(now, Event::Key(Box::new(key)));
        }
        self.balance_now(now);
    }

    pub(super) fn held(&self) -> Micros {
        self.writing.iter().map(|w| w.held).sum()
    }

    pub(super) fn running(&self) -> u32 {
        u32::try_from(self.writing.len()).unwrap_or(u32::MAX)
    }
}
