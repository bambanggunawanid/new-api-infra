use super::keys as k;
use crate::error::StreamError;
use crate::json::plain_integer;
use crate::json::push::{ITEM, Leaf, Sink};
use crate::usage::Reported;

/// The language of the stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Format {
    Messages,
    Chat,
    Responses,
}

/// Bytes of what the model wrote, by kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Written {
    /// Visible text, refusals included.
    pub text: u64,
    /// Arguments of tool calls.
    pub tool_json: u64,
    /// Thinking that was shown, or a summary of it.
    pub thinking: u64,
    /// Signatures and encrypted thinking of the Messages format.
    pub signature: u64,
    /// Encrypted reasoning of the Responses format.
    pub encrypted: u64,
    /// Sum of `estimated_tokens`, the provider's own guess at thinking it does not show.
    pub estimated_tokens: u64,
    /// Tool calls that were begun.
    pub tool_calls: u64,
}

impl Written {
    pub(super) fn add(&mut self, new: &Self) {
        for (sum, new) in [
            (&mut self.text, new.text),
            (&mut self.tool_json, new.tool_json),
            (&mut self.thinking, new.thinking),
            (&mut self.signature, new.signature),
            (&mut self.encrypted, new.encrypted),
            (&mut self.estimated_tokens, new.estimated_tokens),
            (&mut self.tool_calls, new.tool_calls),
        ] {
            *sum = sum.saturating_add(new);
        }
    }

    /// Whether the customer got anything.
    pub const fn any(&self) -> bool {
        self.text | self.tool_json | self.thinking | self.signature | self.encrypted | self.estimated_tokens != 0
            || self.tool_calls != 0
    }
}

/// The kinds of events that matter. Everything else is only forwarded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Event {
    #[default]
    Other,
    MessageStart,
    BlockStart,
    MessageDelta,
    MessageStop,
    Error,
    TextDelta,
    RefusalDelta,
    ArgumentsDelta,
    ReasoningDelta,
    ItemAdded,
    ItemDone,
    /// `response.completed` and `response.incomplete`.
    Finished,
    Failed,
}

impl Event {
    fn of(name: &[u8]) -> Self {
        match name {
            b"message_start" => Self::MessageStart,
            b"content_block_start" => Self::BlockStart,
            b"message_delta" => Self::MessageDelta,
            b"message_stop" => Self::MessageStop,
            b"error" => Self::Error,
            b"response.output_text.delta" => Self::TextDelta,
            b"response.refusal.delta" => Self::RefusalDelta,
            b"response.function_call_arguments.delta" | b"response.custom_tool_call_input.delta" => {
                Self::ArgumentsDelta
            }
            b"response.reasoning_summary_text.delta" | b"response.reasoning_text.delta" => Self::ReasoningDelta,
            b"response.output_item.added" => Self::ItemAdded,
            b"response.output_item.done" => Self::ItemDone,
            b"response.completed" | b"response.incomplete" => Self::Finished,
            b"response.failed" => Self::Failed,
            _ => Self::Other,
        }
    }
}

/// What one event or one complete answer said. Every field has a fixed size or a cut text.
#[derive(Debug)]
pub(super) struct Frame {
    pub format: Format,
    /// The text is one complete answer and not an event.
    pub whole: bool,
    pub event: Event,
    pub usage: Reported,
    pub written: Written,
    /// Length of `delta` when it is a string. Which kind it is may come later in the text.
    pub delta: u64,
    pub stop_reason: Option<String>,
    pub category: Option<String>,
    pub status: Option<String>,
    pub error: Option<StreamError>,
    /// `error` or `message` stood at the top of the event.
    pub top_error: StreamError,
    pub id: Option<String>,
    pub model: Option<String>,
    pub created_at: Option<u64>,
    pub sequence: Option<u64>,
    /// `{"type":"error"}` as a whole answer.
    pub is_error: bool,
}

impl Frame {
    pub fn new(format: Format, whole: bool) -> Self {
        Self {
            format,
            whole,
            event: Event::Other,
            usage: Reported::default(),
            written: Written::default(),
            delta: 0,
            stop_reason: None,
            category: None,
            status: None,
            error: None,
            top_error: StreamError::default(),
            id: None,
            model: None,
            created_at: None,
            sequence: None,
            is_error: false,
        }
    }

    fn usage_leaf(&mut self, path: &[u8], leaf: Leaf<'_>) -> bool {
        match (self.format, path) {
            (Format::Messages, [k::USAGE, rest @ ..] | [k::MESSAGE, k::USAGE, rest @ ..])
            | (Format::Responses, [k::USAGE, rest @ ..] | [k::RESPONSE, k::USAGE, rest @ ..])
            | (
                Format::Chat,
                [k::USAGE, rest @ ..] | [k::X_GROQ, k::USAGE, rest @ ..] | [k::CHOICES, ITEM, k::USAGE, rest @ ..],
            ) => {
                self.usage.set(rest, leaf);
                true
            }
            _ => false,
        }
    }

    fn messages(&mut self, path: &[u8], leaf: Leaf<'_>) {
        let len = length(leaf);
        // `message` of the first event looks like a complete answer.
        let path = if let [k::MESSAGE, rest @ ..] = path { rest } else { path };
        match path {
            [k::DELTA, k::TEXT] | [k::CONTENT_BLOCK, k::TEXT] | [k::CONTENT, ITEM, k::TEXT] => self.written.text += len,
            [k::DELTA, k::PARTIAL_JSON] => self.written.tool_json += len,
            [k::DELTA, k::THINKING] | [k::CONTENT_BLOCK, k::THINKING] | [k::CONTENT, ITEM, k::THINKING] => {
                self.written.thinking += len;
            }
            [k::DELTA, k::SIGNATURE]
            | [k::CONTENT_BLOCK | k::DELTA, k::DATA]
            | [k::CONTENT_BLOCK, k::SIGNATURE]
            | [k::CONTENT, ITEM, k::SIGNATURE | k::DATA] => self.written.signature += len,
            [k::DELTA, k::ESTIMATED] => self.written.estimated_tokens += number(leaf).unwrap_or(0),
            [k::DELTA, k::STOP_REASON] | [k::STOP_REASON] => self.stop_reason = word(leaf),
            [k::DELTA, k::STOP_DETAILS, k::CATEGORY] | [k::STOP_DETAILS, k::CATEGORY] => self.category = word(leaf),
            [k::CONTENT_BLOCK, k::TYPE] | [k::CONTENT, ITEM, k::TYPE] => {
                self.written.tool_calls += u64::from(head(leaf) == b"tool_use");
            }
            _ => {}
        }
    }

    fn chat(&mut self, path: &[u8], leaf: Leaf<'_>) {
        let [k::CHOICES, ITEM, rest @ ..] = path else { return };
        let len = length(leaf);
        match rest {
            [k::FINISH_REASON] => self.stop_reason = word(leaf).or(self.stop_reason.take()),
            [k::DELTA | k::MESSAGE, rest @ ..] => match rest {
                [k::CONTENT | k::REFUSAL] => self.written.text += len,
                [k::REASONING] => self.written.thinking += len,
                [k::TOOL_CALLS, ITEM, k::FUNCTION, k::ARGUMENTS] | [k::TOOL_CALLS, ITEM, k::CUSTOM, k::INPUT] => {
                    self.written.tool_json += len;
                }
                [k::TOOL_CALLS, ITEM, k::ID] => self.written.tool_calls += u64::from(len > 0),
                _ => {}
            },
            _ => {}
        }
    }

    fn responses(&mut self, path: &[u8], leaf: Leaf<'_>) {
        let len = length(leaf);
        if path == [k::DELTA] {
            self.delta = len;
            return;
        }
        if path == [k::SEQUENCE] {
            self.sequence = number(leaf);
            return;
        }
        if let [k::ITEM_OBJECT, rest @ ..] = path {
            match rest {
                [k::ENCRYPTED] => self.written.encrypted += len,
                [k::TYPE] => self.written.tool_calls += u64::from(is_call(head(leaf))),
                _ => {}
            }
            return;
        }
        let path = if let [k::RESPONSE, rest @ ..] = path { rest } else { path };
        match path {
            [k::STATUS] => self.status = word(leaf),
            [k::INCOMPLETE_DETAILS, k::REASON] => self.stop_reason = word(leaf),
            [k::ID] => self.id = word(leaf),
            [k::MODEL] => self.model = word(leaf),
            [k::CREATED_AT] => self.created_at = number(leaf),
            [k::OUTPUT, ITEM, k::CONTENT, ITEM, k::TEXT | k::REFUSAL] => self.written.text += len,
            [k::OUTPUT, ITEM, k::SUMMARY, ITEM, k::TEXT] => self.written.thinking += len,
            [k::OUTPUT, ITEM, k::ARGUMENTS | k::INPUT] => self.written.tool_json += len,
            [k::OUTPUT, ITEM, k::ENCRYPTED] => self.written.encrypted += len,
            [k::OUTPUT, ITEM, k::TYPE] => self.written.tool_calls += u64::from(is_call(head(leaf))),
            _ => {}
        }
    }

    fn errors(&mut self, path: &[u8], leaf: Leaf<'_>) {
        let path = if let [k::RESPONSE, rest @ ..] = path { rest } else { path };
        let (error, last) = match path {
            [k::ERROR] => {
                // Some makers send only a sentence.
                if let Some(message) = text(leaf) {
                    self.error = Some(StreamError { message, ..StreamError::default() });
                }
                return;
            }
            [k::ERROR, rest @ ..] => (self.error.get_or_insert_default(), rest),
            [k::CODE | k::MESSAGE] => (&mut self.top_error, path),
            _ => return,
        };
        let place = match last {
            [k::TYPE] => &mut error.kind,
            [k::CODE] | [k::DETAILS, k::ERROR_CODE] => &mut error.code,
            [k::MESSAGE] => &mut error.message,
            _ => return,
        };
        if let Some(text) = text(leaf) {
            *place = text;
        }
    }
}

impl Sink for Frame {
    fn step(key: &[u8]) -> u8 {
        k::step(key)
    }

    fn leaf(&mut self, path: &[u8], leaf: Leaf<'_>) {
        if self.usage_leaf(path, leaf) {
            return;
        }
        if path == [k::TYPE] {
            self.is_error = head(leaf) == b"error";
            if !self.whole {
                self.event = Event::of(head(leaf));
            }
            return;
        }
        self.errors(path, leaf);
        match self.format {
            Format::Messages => self.messages(path, leaf),
            Format::Chat => self.chat(path, leaf),
            Format::Responses => self.responses(path, leaf),
        }
    }

    fn open(&mut self, path: &[u8]) {
        if path.contains(&k::ITERATIONS)
            && let Some(place) = path.iter().position(|step| *step == k::USAGE)
        {
            self.usage.open(path.get(place + 1..).unwrap_or_default());
        }
        // An error object may have no field we know, and still it is an error.
        if matches!(path, [k::ERROR] | [k::RESPONSE, k::ERROR]) {
            self.error.get_or_insert_default();
        }
    }

    fn close(&mut self, path: &[u8], len: u64) {
        // Tools that arrive whole have their input as an object. `{}` is only the placeholder before the deltas.
        let is_input = match self.format {
            Format::Messages => matches!(
                path,
                [k::CONTENT_BLOCK, k::INPUT] | [k::CONTENT, ITEM, k::INPUT] | [k::MESSAGE, k::CONTENT, ITEM, k::INPUT]
            ),
            Format::Responses => matches!(
                path,
                [k::ITEM_OBJECT, k::ARGUMENTS]
                    | [k::OUTPUT, ITEM, k::ARGUMENTS]
                    | [k::RESPONSE, k::OUTPUT, ITEM, k::ARGUMENTS]
            ),
            Format::Chat => false,
        };
        if is_input && len > 2 {
            self.written.tool_json += len;
        }
    }
}

fn is_call(kind: &[u8]) -> bool {
    matches!(kind, b"function_call" | b"custom_tool_call" | b"tool_search_call")
}

const fn head<'a>(leaf: Leaf<'a>) -> &'a [u8] {
    match leaf {
        Leaf::Text { head, .. } => head,
        _ => &[],
    }
}

const fn length(leaf: Leaf<'_>) -> u64 {
    match leaf {
        Leaf::Text { len, .. } => len,
        _ => 0,
    }
}

fn number(leaf: Leaf<'_>) -> Option<u64> {
    if let Leaf::Number(number) = leaf { plain_integer(number) } else { None }
}

fn text(leaf: Leaf<'_>) -> Option<String> {
    if let Leaf::Text { head, .. } = leaf { Some(String::from_utf8_lossy(head).into_owned()) } else { None }
}

/// A short name, such as a stop reason or an id.
fn word(leaf: Leaf<'_>) -> Option<String> {
    text(leaf).map(|mut word| {
        let cut = word.floor_char_boundary(128);
        word.truncate(cut);
        word
    })
}
