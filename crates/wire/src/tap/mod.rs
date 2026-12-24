//! Reads the numbers out of an answer while it passes by. It keeps a few hundred bytes, however long a line is.

mod frame;
mod keys;

use blance_money::Usage;

pub use frame::Written;
use frame::{Event, Format, Frame};

use crate::Endpoint;
use crate::error::{LastResponse, StreamError};
use crate::json::push::Push;
use crate::sse::{self, Splitter};
use crate::usage::{Reported, Shape, Used};

/// What an answer has said so far.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    /// How much the model wrote.
    pub written: Written,
    /// `stop_reason`, `finish_reason` or the reason of an incomplete response, as the provider wrote it.
    pub stop_reason: Option<String>,
    /// `stop_details.category` of a refusal.
    pub refusal_category: Option<String>,
    /// The provider reported an error.
    pub error: Option<StreamError>,
    /// The normal end marker came: `message_stop`, `[DONE]`, `response.completed` or `response.incomplete`, or the
    /// complete answer was read.
    pub ended: bool,
    /// The numbers are final, not the first ones of a stream that goes on.
    pub usage_is_final: bool,
    /// Events whose JSON could not be read.
    pub unreadable: u64,
    reported: Option<Reported>,
    /// The provider has counted output, and not only opened the stream with a first number.
    output_counted: bool,
    /// The customer gets the answer in one piece, so before its end he has nothing.
    in_one_piece: bool,
}

impl Seen {
    /// Whether the customer can have got anything the model wrote. A complete answer that broke off is worth nothing.
    pub const fn delivered(&self) -> bool {
        self.written.any() && (self.ended || !self.in_one_piece)
    }

    /// Whether the provider has said how much input it counted.
    pub fn input_reported(&self) -> bool {
        self.reported.as_ref().is_some_and(Reported::has_input)
    }

    /// Whether the provider has counted output. The number in the first event of the Messages format does not count,
    /// and neither does a 0: they are always there, and thinking that follows in silence is not in them.
    pub const fn output_reported(&self) -> bool {
        self.output_counted
    }

    /// Whether the answer is complete. Some makers of the Chat format leave out `[DONE]`, so there a finish reason
    /// is enough once the connection has ended well.
    pub const fn complete(&self, format_is_chat: bool) -> bool {
        self.error.is_none() && (self.ended || (format_is_chat && self.stop_reason.is_some()))
    }
}

/// Reads one answer. Feed it every byte that is forwarded.
pub struct Tap {
    splitter: Splitter,
    line: Line,
}

/// The part that is told what the splitter finds.
struct Line {
    json: Push,
    frame: Frame,
    /// The first bytes of the data, to recognise `[DONE]`.
    start: [u8; 8],
    start_len: usize,
    thinking_apart: bool,
    /// Chat: nothing was written after the last numbers.
    up_to_date: bool,
    seen: Seen,
    last: LastResponse,
}

impl Tap {
    /// A tap for the answer of this endpoint. `stream`: it arrives as events, not as one JSON text.
    pub fn new(endpoint: Endpoint, stream: bool) -> Self {
        let format = match endpoint {
            Endpoint::Messages | Endpoint::CountTokens => Format::Messages,
            Endpoint::Chat | Endpoint::Embeddings => Format::Chat,
            Endpoint::Responses => Format::Responses,
        };
        let line = Line {
            json: Push::default(),
            frame: Frame::new(format, !stream),
            start: [0; 8],
            start_len: 0,
            thinking_apart: false,
            up_to_date: false,
            seen: Seen { in_one_piece: !stream, ..Seen::default() },
            last: LastResponse::default(),
        };
        Self { splitter: Splitter::default(), line }
    }

    /// The customer did not ask for a stream: what arrives is collected and handed over at its end.
    #[must_use]
    pub const fn collected(mut self) -> Self {
        self.line.seen.in_one_piece = true;
        self
    }

    /// This maker reports thinking next to the output and not inside it.
    #[must_use]
    pub const fn thinking_apart(mut self, apart: bool) -> Self {
        self.line.thinking_apart = apart;
        self
    }

    /// Reads the next piece of the answer.
    pub fn feed(&mut self, piece: &[u8]) {
        if self.line.frame.whole {
            self.line.json.feed(piece, &mut self.line.frame);
        } else {
            self.splitter.push(piece, &mut self.line);
        }
    }

    /// The connection has ended. For an answer in one piece only this call takes over what was read.
    pub fn finish(&mut self) {
        if self.line.frame.whole {
            self.line.json.finish(&mut self.line.frame);
            if self.line.json.done() {
                self.line.apply();
            } else if self.line.json.started() {
                self.line.keep_part();
            }
        } else {
            self.splitter.finish(&mut self.line);
        }
    }

    /// What the answer has said so far.
    pub const fn seen(&self) -> &Seen {
        &self.line.seen
    }

    /// The numbers the provider has reported so far, in our shape.
    pub fn used(&self) -> Option<Used> {
        self.line.used()
    }

    /// Whether something of our own, such as a ping, may be written after the last byte.
    pub fn between_events(&self) -> bool {
        self.splitter.between_events()
    }

    /// What a broken `/v1/responses` stream needs for its last frame.
    pub fn last_response(&self) -> LastResponse {
        let usage = self.used().map_or_else(Usage::default, |used| used.usage);
        LastResponse { usage, ..self.line.last.clone() }
    }
}

impl sse::Sink for Line {
    fn data(&mut self, part: &[u8]) {
        if self.start_len < self.start.len() {
            let taken = part.len().min(self.start.len() - self.start_len);
            self.start[self.start_len..self.start_len + taken].copy_from_slice(&part[..taken]);
            self.start_len += taken;
        }
        self.json.feed(part, &mut self.frame);
    }

    fn data_end(&mut self) {
        self.json.feed(b"\n", &mut self.frame);
    }

    fn end(&mut self) {
        let done = self.start[..self.start_len].trim_ascii() == b"[DONE]";
        if done {
            self.seen.ended |= self.frame.format == Format::Chat;
            self.seen.usage_is_final |= self.up_to_date;
        } else if self.json.done() {
            self.apply();
        } else if self.json.started() {
            self.seen.unreadable = self.seen.unreadable.saturating_add(1);
        }
        self.frame = Frame::new(self.frame.format, false);
        self.json.reset();
        self.start_len = 0;
    }
}

impl Line {
    fn shape(&self) -> Shape {
        match self.frame.format {
            Format::Messages => Shape::Messages,
            Format::Chat => Shape::Chat,
            Format::Responses => Shape::Responses,
        }
    }

    fn used(&self) -> Option<Used> {
        self.seen.reported.as_ref().map(|r| r.used(self.shape(), self.thinking_apart))
    }

    /// Takes over what the finished event said.
    fn apply(&mut self) {
        match self.frame.format {
            Format::Messages => self.messages(),
            Format::Chat => self.chat(),
            Format::Responses => self.responses(),
        }
    }

    /// A complete answer that broke off: what it said until then counts, but nothing in it is the last word.
    fn keep_part(&mut self) {
        self.seen.unreadable = self.seen.unreadable.saturating_add(1);
        self.seen.written.add(&self.frame.written);
        self.usage(false);
    }

    fn usage(&mut self, is_final: bool) {
        let new = std::mem::take(&mut self.frame.usage);
        if new.is_empty() {
            return;
        }
        self.seen.usage_is_final |= is_final;
        // Makers of the Chat format that send numbers in every chunk begin with 0.
        let begins = match self.frame.format {
            Format::Messages => self.frame.event == Event::MessageStart,
            Format::Chat | Format::Responses => new.used(self.shape(), self.thinking_apart).usage.output == 0,
        };
        self.seen.output_counted |= new.has_output() && !begins;
        match &mut self.seen.reported {
            // Only the Messages format spreads one report over two events. Elsewhere the last one is complete.
            Some(old) if self.frame.format == Format::Messages => old.update(new),
            place => *place = Some(new),
        }
    }

    fn error(&mut self) {
        self.seen.error = Some(self.frame.error.take().unwrap_or_default());
    }

    fn stop(&mut self) {
        if let Some(reason) = self.frame.stop_reason.take() {
            self.seen.stop_reason = Some(reason);
            self.seen.refusal_category = self.frame.category.take();
        }
    }

    fn messages(&mut self) {
        if self.frame.is_error || self.frame.error.is_some() {
            self.error();
            return;
        }
        self.seen.written.add(&self.frame.written);
        // The numbers of the first event are only the beginning, and there can be several `message_delta`.
        let stops = self.frame.stop_reason.is_some() || self.frame.event == Event::MessageStop;
        self.usage(self.frame.whole);
        self.seen.usage_is_final |= self.seen.output_counted && stops;
        self.stop();
        self.seen.ended |= self.frame.whole || self.frame.event == Event::MessageStop;
    }

    fn chat(&mut self) {
        if self.frame.error.is_some() {
            self.error();
            return;
        }
        self.seen.written.add(&self.frame.written);
        self.stop();
        // Some makers send numbers in every chunk, or only in the first. They are the last word when the answer has
        // stopped and nothing was written after them.
        self.up_to_date &= !self.frame.written.any();
        self.up_to_date |= !self.frame.usage.is_empty();
        self.usage(false);
        self.seen.usage_is_final = self.up_to_date && (self.frame.whole || self.seen.stop_reason.is_some());
        self.seen.ended |= self.frame.whole;
    }

    fn responses(&mut self) {
        if let Some(sequence) = self.frame.sequence {
            self.last.sequence = sequence;
        }
        for (place, new) in [(&mut self.last.id, self.frame.id.take()), (&mut self.last.model, self.frame.model.take())]
        {
            if let Some(new) = new {
                *place = new;
            }
        }
        self.last.created_at = self.frame.created_at.unwrap_or(self.last.created_at);

        let mut written = Written::default();
        match self.frame.event {
            Event::TextDelta | Event::RefusalDelta => written.text = self.frame.delta,
            Event::ArgumentsDelta => written.tool_json = self.frame.delta,
            Event::ReasoningDelta => written.thinking = self.frame.delta,
            Event::ItemAdded => written.tool_calls = self.frame.written.tool_calls,
            // Encrypted reasoning, and arguments that are an object and never came in pieces.
            Event::ItemDone => {
                written.encrypted = self.frame.written.encrypted;
                written.tool_json = self.frame.written.tool_json;
            }
            _ => {}
        }
        self.seen.written.add(&written);

        let status = self.frame.status.take();
        let failed = self.frame.event == Event::Failed || status.as_deref() == Some("failed");
        if self.frame.event == Event::Error || self.frame.error.is_some() || failed {
            self.usage(true);
            if self.frame.error.is_none() {
                self.frame.error = Some(std::mem::take(&mut self.frame.top_error));
            }
            self.error();
            return;
        }
        if self.frame.event == Event::Finished || self.frame.whole {
            // The last event repeats the whole answer. It counts only when nothing came before it.
            if !self.seen.written.any() {
                self.seen.written = self.frame.written;
            }
            self.usage(true);
            self.stop();
            self.seen.ended = true;
        }
    }
}
