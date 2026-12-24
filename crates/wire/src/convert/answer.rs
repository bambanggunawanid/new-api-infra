//! Turns the provider's answer into the client's format while it arrives, or collects it.

use blance_money::Usage;
use bytes::Bytes;

use super::step::Writer;
use super::to_chat::{self, Head};
use super::{from_messages, from_responses, to_messages};
use crate::Endpoint;
use crate::json::Node;
use crate::sse::{Event, Reader};
use crate::tap::{Seen, Tap};
use crate::usage::Used;

/// The largest event that is read as a whole. Only the last event of Responses gets larger, and it is not needed.
const LARGEST_EVENT: usize = 8 << 20;
/// The largest answer that is collected.
pub const LARGEST_ANSWER: usize = 64 << 20;

/// How a Chat client wants its answer.
#[derive(Clone, Debug)]
pub struct ChatOptions {
    /// The name the client asked for.
    pub model: String,
    /// Seconds since 1970.
    pub created: u64,
    /// The client asked for a stream.
    pub stream: bool,
    /// The client asked for `stream_options.include_usage`.
    pub include_usage: bool,
}

/// The collected answer or a single event is larger than anything a model writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the answer of the provider is too large")]
pub struct TooLarge;

/// Converts one streamed answer. It has the tap inside, so one object gives both the bytes for the client and the
/// numbers for the settlement.
///
/// When the provider reports an error, nothing further is written: [`AnswerConverter::seen`] has the error, and the
/// caller ends the stream with [`crate::error::error_frames`].
pub struct AnswerConverter {
    reader: Reader,
    tap: Tap,
    source: Source,
    target: Target,
    too_large: bool,
    /// The last event of the answer has come. Whatever follows is not read.
    over: bool,
}

enum Source {
    Messages,
    Responses(from_responses::Reader),
}

enum Target {
    ChatFrames(to_chat::Frames),
    Chat(to_chat::Whole),
    MessagesFrames(to_messages::Frames),
    Messages(to_messages::Whole),
}

impl AnswerConverter {
    /// For a Chat client whose request went to a Claude model.
    pub fn messages_to_chat(options: ChatOptions) -> Self {
        let head = Head { id: String::new(), model: options.model, created: options.created };
        let target = if options.stream {
            Target::ChatFrames(to_chat::Frames::new(head, options.include_usage))
        } else {
            Target::Chat(to_chat::Whole::new(head))
        };
        Self::new(Endpoint::Messages, Source::Messages, target)
    }

    /// For a Messages client whose request went to an OpenAI model. `model` is the name the client asked for.
    pub fn responses_to_messages(model: String, stream: bool) -> Self {
        let target = if stream {
            Target::MessagesFrames(to_messages::Frames::new(model))
        } else {
            Target::Messages(to_messages::Whole::new(model))
        };
        Self::new(Endpoint::Responses, Source::Responses(from_responses::Reader::default()), target)
    }

    fn new(endpoint: Endpoint, source: Source, target: Target) -> Self {
        let tap = Tap::new(endpoint, true);
        let tap = if matches!(target, Target::Chat(_) | Target::Messages(_)) { tap.collected() } else { tap };
        Self { reader: Reader::new(LARGEST_EVENT), tap, source, target, too_large: false, over: false }
    }

    /// Takes the next piece from the provider and gives the bytes for the client, which are often none.
    pub fn push(&mut self, piece: &[u8]) -> Result<Bytes, TooLarge> {
        self.tap.feed(piece);
        self.reader.push(piece);
        self.events()
    }

    /// The provider's connection has ended.
    pub fn finish(&mut self) -> Result<Bytes, TooLarge> {
        self.tap.finish();
        self.reader.finish();
        self.events()
    }

    /// The answer in one piece, once [`Seen::ended`] is true. Only for clients that did not ask for a stream.
    pub fn take_body(&mut self) -> Option<Bytes> {
        let body = match &mut self.target {
            Target::Chat(whole) => whole.body.take(),
            Target::Messages(whole) => whole.body.take(),
            Target::ChatFrames(_) | Target::MessagesFrames(_) => None,
        };
        body.map(Bytes::from)
    }

    /// What the provider's answer has said so far.
    pub const fn seen(&self) -> &Seen {
        self.tap.seen()
    }

    /// The numbers the provider has reported so far, in our shape.
    pub fn used(&self) -> Option<Used> {
        self.tap.used()
    }

    fn events(&mut self) -> Result<Bytes, TooLarge> {
        let usage = self.tap.used().map_or_else(Usage::default, |used| used.usage);
        while let Some(event) = self.reader.next() {
            self.event(&event, &usage)?;
        }
        Ok(match &mut self.target {
            Target::ChatFrames(frames) => std::mem::take(&mut frames.out).into(),
            Target::MessagesFrames(frames) => std::mem::take(&mut frames.out).into(),
            Target::Chat(_) | Target::Messages(_) => Bytes::new(),
        })
    }

    fn event(&mut self, event: &Event, usage: &Usage) -> Result<(), TooLarge> {
        if self.too_large {
            return Err(TooLarge);
        }
        if self.over {
            return Ok(());
        }
        let last = matches!(event.name.as_str(), "response.completed" | "response.incomplete");
        if event.too_large && !last {
            self.too_large = true;
            return Err(TooLarge);
        }
        let node = Node::parse(event.data.as_bytes()).ok();
        if self.source.is_error(event, node) {
            return Ok(());
        }
        let seen = self.tap.seen();
        let kind = node.map(|node| node.text("type")).filter(|kind| !kind.is_empty());
        self.over = matches!(
            kind.as_deref().unwrap_or(&event.name),
            "message_stop" | "response.completed" | "response.incomplete"
        );
        match &mut self.target {
            Target::ChatFrames(out) => self.source.read(event, node, seen, usage, out),
            Target::Chat(out) => self.source.read(event, node, seen, usage, out),
            Target::MessagesFrames(out) => self.source.read(event, node, seen, usage, out),
            Target::Messages(out) => self.source.read(event, node, seen, usage, out),
        }
        let collected = match &self.target {
            Target::Chat(whole) => whole.size,
            Target::Messages(whole) => whole.size,
            Target::ChatFrames(_) | Target::MessagesFrames(_) => 0,
        };
        self.too_large = collected > LARGEST_ANSWER;
        if self.too_large { Err(TooLarge) } else { Ok(()) }
    }
}

impl Source {
    /// Errors are the caller's business: the customer reads our words, not the provider's.
    fn is_error(&self, event: &Event, node: Option<Node<'_>>) -> bool {
        event.name == "error"
            || event.name == "response.failed"
            || node.is_some_and(|n| matches!(&*n.text("type"), "error" | "response.failed"))
    }

    fn read(&mut self, event: &Event, node: Option<Node<'_>>, seen: &Seen, usage: &Usage, out: &mut impl Writer) {
        match self {
            Self::Messages => {
                if let Some(node) = node {
                    from_messages::event(node, usage, out);
                }
            }
            Self::Responses(reader) => {
                // The name stands in the data too; some makers send only that.
                let name = node.map(|n| n.text("type")).filter(|n| !n.is_empty());
                reader.event(name.as_deref().unwrap_or(&event.name), node, seen, usage, out);
            }
        }
    }
}

/// Converts a complete Messages answer for a Chat client. `None` when it is not a message.
pub fn chat_answer(message: &[u8], model: String, created: u64) -> Option<Bytes> {
    let (node, _, usage) = complete(Endpoint::Messages, message)?;
    let mut out = to_chat::Whole::new(Head { id: String::new(), model, created });
    from_messages::whole(node, &usage, &mut out);
    out.body.map(Bytes::from)
}

/// Converts a complete Responses answer for a Messages client. `None` when it is not a finished response.
pub fn messages_answer(response: &[u8], model: String) -> Option<Bytes> {
    let (node, seen, usage) = complete(Endpoint::Responses, response)?;
    let mut out = to_messages::Whole::new(model);
    from_responses::Reader::default().whole(node, &seen, &usage, &mut out);
    out.body.map(Bytes::from)
}

fn complete(endpoint: Endpoint, body: &[u8]) -> Option<(Node<'_>, Seen, Usage)> {
    let mut tap = Tap::new(endpoint, false);
    tap.feed(body);
    tap.finish();
    let node = Node::parse(body).ok()?;
    if !tap.seen().ended || tap.seen().error.is_some() {
        return None;
    }
    let usage = tap.used().map_or_else(Usage::default, |used| used.usage);
    Some((node, tap.seen().clone(), usage))
}
