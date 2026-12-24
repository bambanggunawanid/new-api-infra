use std::sync::Arc;
use std::time::Duration;

use blance_money::Usage;
use bytes::Bytes;
use http::StatusCode;
use serde_json::Value;

use super::ApiError;
use super::play::{Act, Play};
use crate::net::{Chunks, Gate};

/// Input tokens of an answer that says nothing else.
const PLAIN_INPUT: u64 = 25;

/// A part of what the model says.
#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    /// Text, `times` times in a row. One word is one token and one event.
    Text {
        /// The words.
        words: Arc<str>,
        /// How often they come.
        times: usize,
    },
    /// Thinking.
    Thinking(ThinkingBlock),
    /// A call of a tool.
    Tool {
        /// `toolu_…` or `call_…`; made up when empty.
        id: String,
        /// The tool.
        name: String,
        /// Its input as JSON text, passed on exactly like this. Eight bytes are one token and one event.
        input: String,
    },
}

/// Thinking as Anthropic sends it, or a `reasoning` item of `/v1/responses`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThinkingBlock {
    /// What it costs.
    pub tokens: u64,
    /// The words. They are shown only when the request asks for them (`thinking.display`).
    pub text: String,
    /// Length of `signature` or `encrypted_content`.
    pub sealed_bytes: usize,
    /// Whether hidden thinking reports `estimated_tokens`, given that the request has the beta value for it. The
    /// numbers come in steps of at most 50 and add up to `tokens`, rounded down to a multiple of 10.
    pub estimates: bool,
}

/// Why the model stopped.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Stop {
    /// It was done, or it calls a tool when the answer has one.
    #[default]
    Done,
    /// The limit of the request.
    Limit,
    /// The context window is full.
    ContextFull,
    /// A stop sequence of the request.
    Sequence(String),
    /// The model declined; the text is Anthropic's category.
    Refused(String),
}

/// One entry of Anthropic's `usage.iterations`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Iteration {
    /// `message`, `compaction`, `advisor_message`, `fallback_message`
    pub kind: String,
    /// The model, where the entry names one.
    pub model: Option<String>,
    /// What this step used.
    pub usage: Usage,
}

/// Which token numbers are left out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Missing {
    #[default]
    Nothing,
    AtTheEnd,
    Everything,
}

#[derive(Clone, Debug)]
pub(crate) struct Message {
    pub(crate) blocks: Vec<Block>,
    pub(crate) usage: Option<Usage>,
    pub(crate) early_usage: Option<Usage>,
    pub(crate) stop: Stop,
    pub(crate) model: Option<String>,
    pub(crate) iterations: Option<Vec<Iteration>>,
    pub(crate) missing: Missing,
    pub(crate) ignores_limit: bool,
    pub(crate) final_padding: usize,
    pub(crate) pings: usize,
}

#[derive(Clone, Debug)]
pub(crate) enum What {
    Message(Message),
    /// Only for the two counters.
    Tokens(u64),
    Error(ApiError),
    Raw {
        status: u16,
        kind: String,
        body: Bytes,
    },
    Hang,
    Lost,
}

/// What the stand-in answers to one request: what the model says, and how it arrives.
///
/// `Answer::text("Halo").think(200).gap(Duration::from_millis(5)).cut_after(4)`
#[derive(Clone, Debug)]
pub struct Answer {
    pub(crate) what: What,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) play: Play,
}

impl Default for Answer {
    fn default() -> Self {
        Self::text("Hello from the mock model.")
    }
}

impl Answer {
    fn of(what: What) -> Self {
        Self { what, headers: Vec::new(), play: Play::default() }
    }

    /// The model says this. Every word is one output token; the input is 25 tokens. [`Answer::usage`] changes that.
    pub fn text(text: &str) -> Self {
        Self::empty().and_text(text)
    }

    /// The model says nothing.
    pub fn empty() -> Self {
        Self::of(What::Message(Message {
            blocks: Vec::new(),
            usage: None,
            early_usage: None,
            stop: Stop::Done,
            model: None,
            iterations: None,
            missing: Missing::Nothing,
            ignores_limit: false,
            final_padding: 0,
            pings: 1,
        }))
    }

    /// An answer of exactly this many output tokens. In a stream it takes no memory, however long it is.
    pub fn long(tokens: usize) -> Self {
        Self::empty().block(Block::Text { words: "word ".into(), times: tokens })
    }

    /// The model calls a tool. `input` is passed on as it stands.
    pub fn tool(name: &str, input: &str) -> Self {
        Self::empty().and_tool(name, input)
    }

    /// For the two token counters: this number.
    pub fn count(tokens: u64) -> Self {
        Self::of(What::Tokens(tokens))
    }

    /// An error instead of an answer.
    pub fn error(error: ApiError) -> Self {
        Self::of(What::Error(error))
    }

    /// Any bytes.
    pub fn raw(status: u16, content_type: &str, body: impl Into<Bytes>) -> Self {
        Self::of(What::Raw { status, kind: content_type.to_owned(), body: body.into() })
    }

    /// The page that Cloudflare shows instead of the provider's answer: 502, 504, 520 to 527.
    pub fn edge_page(status: u16) -> Self {
        let page = format!(
            "<!DOCTYPE html><html><head><title>api.provider.example | {status}</title></head><body><h1>Error \
             {status}</h1><p>Ray ID: 9b0000000000beef</p></body></html>"
        );
        Self::raw(status, "text/html; charset=UTF-8", page)
    }

    /// A redirect. No client of ours may follow it.
    pub fn redirect(status: u16, to: &str) -> Self {
        Self::raw(status, "text/html", "").header("location", to)
    }

    /// Never answers; the connection stays open.
    pub fn hang() -> Self {
        Self::of(What::Hang)
    }

    /// Reads the request and closes the connection without an answer.
    pub fn lost() -> Self {
        Self::of(What::Lost)
    }

    fn message(mut self, change: impl FnOnce(&mut Message)) -> Self {
        if let What::Message(message) = &mut self.what {
            change(message);
        }
        self
    }

    /// Gives every call of a tool an id that no other answer has: programs that go on for several turns take two calls
    /// with one id for the same call.
    pub(super) fn name_the_calls(&mut self, number: usize, anthropic: bool) {
        let kind = if anthropic { "toolu_01" } else { "call_" };
        let What::Message(message) = &mut self.what else { return };
        for (at, block) in message.blocks.iter_mut().enumerate() {
            if let Block::Tool { id, .. } = block
                && id.is_empty()
            {
                *id = format!("{kind}Mock{number:010}x{at:09}");
            }
        }
    }

    /// Adds a part.
    #[must_use]
    pub fn block(self, block: Block) -> Self {
        self.message(|m| m.blocks.push(block))
    }

    /// Adds a text part.
    #[must_use]
    pub fn and_text(self, text: &str) -> Self {
        self.block(Block::Text { words: text.into(), times: 1 })
    }

    /// Adds a call of a tool.
    #[must_use]
    pub fn and_tool(self, name: &str, input: &str) -> Self {
        self.block(Block::Tool { id: String::new(), name: name.to_owned(), input: input.to_owned() })
    }

    /// Puts hidden thinking of this many tokens before everything else. It counts as output.
    #[must_use]
    pub fn think(self, tokens: u64) -> Self {
        let sealed_bytes = usize::try_from(tokens.saturating_mul(6)).unwrap_or(usize::MAX).clamp(64, 4 << 20);
        self.think_as(ThinkingBlock { tokens, text: "Let me see.".to_owned(), sealed_bytes, estimates: true })
    }

    /// Puts this thinking before everything else.
    #[must_use]
    pub fn think_as(self, thinking: ThinkingBlock) -> Self {
        self.message(|m| m.blocks.insert(0, Block::Thinking(thinking)))
    }

    /// Exactly these token numbers, whatever the model says. `thinking` is part of `output`. For the OpenAI formats
    /// `write_5m` is the 30-minute cache and `write_1h` the 12-hour cache.
    #[must_use]
    pub fn usage(self, usage: Usage) -> Self {
        self.message(|m| m.usage = Some(usage))
    }

    /// Anthropic streams: the numbers in `message_start`, when they differ from the final ones.
    #[must_use]
    pub fn usage_at_start(self, usage: Usage) -> Self {
        self.message(|m| m.early_usage = Some(usage))
    }

    /// Reports no token numbers at all.
    #[must_use]
    pub fn without_usage(self) -> Self {
        self.message(|m| m.missing = Missing::Everything)
    }

    /// Anthropic streams: numbers in `message_start`, none at the end. The same as no usage in the OpenAI formats.
    #[must_use]
    pub fn without_final_usage(self) -> Self {
        self.message(|m| m.missing = Missing::AtTheEnd)
    }

    /// Anthropic's `usage.iterations`; an empty list is sent as `[]`.
    #[must_use]
    pub fn iterations(self, steps: Vec<Iteration>) -> Self {
        self.message(|m| m.iterations = Some(steps))
    }

    /// Why the model stopped.
    #[must_use]
    pub fn stop(self, stop: Stop) -> Self {
        self.message(|m| m.stop = stop)
    }

    /// The model name in the answer, when it is not the one that was asked for.
    #[must_use]
    pub fn from_model(self, model: &str) -> Self {
        self.message(|m| m.model = Some(model.to_owned()))
    }

    /// Goes over the output limit of the request. Without this the answer ends there, as the real services do.
    #[must_use]
    pub fn ignoring_the_limit(self) -> Self {
        self.message(|m| m.ignores_limit = true)
    }

    /// Makes the event with the final numbers at least this large.
    #[must_use]
    pub fn final_event_of(self, bytes: usize) -> Self {
        self.message(|m| m.final_padding = bytes)
    }

    /// How many `ping` events an Anthropic stream has after the first content block began. One without this.
    #[must_use]
    pub fn pings(self, count: usize) -> Self {
        self.message(|m| m.pings = count)
    }

    /// Adds a response header.
    #[must_use]
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }

    // How it arrives.

    fn playing(mut self, change: impl FnOnce(&mut Play)) -> Self {
        change(&mut self.play);
        self
    }

    /// Time until the status is sent.
    #[must_use]
    pub fn status_after(self, time: Duration) -> Self {
        self.playing(|p| p.status_after = time)
    }

    /// The status is sent when the test opens the gate.
    #[must_use]
    pub fn status_at(self, gate: &Gate) -> Self {
        self.playing(|p| p.status_gate = Some(gate.clone()))
    }

    /// Time before every event.
    #[must_use]
    pub fn gap(self, time: Duration) -> Self {
        self.playing(|p| p.gap = time)
    }

    /// How the bytes are cut.
    #[must_use]
    pub fn chunks(self, chunks: Chunks) -> Self {
        self.playing(|p| p.chunks = chunks)
    }

    /// Ends lines with CR LF, which the format allows.
    #[must_use]
    pub fn crlf(self) -> Self {
        self.playing(|p| p.crlf = true)
    }

    fn act(self, before: usize, act: Act) -> Self {
        self.playing(|p| p.acts.push((before, act)))
    }

    /// Waits this long after `events` events.
    #[must_use]
    pub fn pause_after(self, events: usize, time: Duration) -> Self {
        self.act(events, Act::Pause(time))
    }

    /// Waits after `events` events until the test opens the gate.
    #[must_use]
    pub fn gate_after(self, events: usize, gate: &Gate) -> Self {
        self.act(events, Act::Gate(gate.clone()))
    }

    /// Sends `events` events and then nothing more, with an open connection.
    #[must_use]
    pub fn hang_after(self, events: usize) -> Self {
        self.act(events, Act::Hang)
    }

    /// Breaks the connection after `events` events.
    #[must_use]
    pub fn cut_after(self, events: usize) -> Self {
        self.act(events, Act::Cut)
    }

    /// Breaks the connection after this many bytes of the body.
    #[must_use]
    pub fn cut_at_byte(self, bytes: usize) -> Self {
        self.playing(|p| p.cut_at_byte = Some(bytes))
    }

    /// Ends the stream in an orderly way after `events` events, without the normal end marker.
    #[must_use]
    pub fn end_after(self, events: usize) -> Self {
        self.act(events, Act::End)
    }

    /// Sends an error event after `events` events and ends the stream.
    #[must_use]
    pub fn error_after(self, events: usize, error: ApiError) -> Self {
        self.act(events, Act::Error(Box::new(error)))
    }

    /// The token numbers this answer reports when the request's limit is `limit`.
    pub fn tokens(&self, limit: Option<u64>) -> Usage {
        match &self.what {
            What::Message(message) => message.within(limit).usage,
            What::Tokens(tokens) => Usage { input: *tokens, ..Usage::default() },
            _ => Usage::default(),
        }
    }

    pub(crate) fn status(&self) -> StatusCode {
        match &self.what {
            What::Error(error) => error.http_status(),
            What::Raw { status, .. } => StatusCode::from_u16(*status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            _ => StatusCode::OK,
        }
    }
}

/// What is really said after the limit was applied.
pub(crate) struct Said {
    pub(crate) blocks: Vec<Spoken>,
    pub(crate) usage: Usage,
    pub(crate) stop: Stop,
}

/// A block of which only the first `most` events are said.
#[derive(Clone, Debug)]
pub(crate) struct Spoken {
    pub(crate) block: Block,
    pub(crate) most: usize,
}

impl Block {
    /// Visible tokens, one per event.
    fn pieces_in_all(&self) -> usize {
        match self {
            Self::Text { words, times } => split_words(words).count().saturating_mul(*times),
            Self::Tool { input, .. } => split_bytes(input).count(),
            Self::Thinking(_) => 0,
        }
    }
}

impl Spoken {
    /// The pieces of the text or of the tool's input, one per event.
    pub(crate) fn pieces(&self) -> Box<dyn Iterator<Item = String> + Send> {
        match &self.block {
            Block::Text { words, times } => {
                let one: Vec<String> = split_words(words).map(str::to_owned).collect();
                Box::new(std::iter::repeat_n(one, *times).flatten().take(self.most))
            }
            Block::Tool { input, .. } => {
                let all: Vec<String> = split_bytes(input).map(str::to_owned).collect();
                Box::new(all.into_iter().take(self.most))
            }
            Block::Thinking(_) => Box::new(std::iter::empty()),
        }
    }

    pub(crate) fn whole(&self) -> String {
        self.pieces().collect()
    }
}

/// Words with the space that follows them.
fn split_words(text: &str) -> impl Iterator<Item = &str> {
    text.split_inclusive(' ').filter(|word| !word.is_empty())
}

/// Pieces of about eight bytes that end between two characters.
fn split_bytes(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        let end = (8..=rest.len()).find(|at| rest.is_char_boundary(*at)).unwrap_or(rest.len());
        let (piece, tail) = rest.split_at(end);
        rest = tail;
        (!piece.is_empty()).then_some(piece)
    })
}

impl Message {
    /// Applies the output limit of a request: thinking counts first, then the parts in order.
    pub(crate) fn within(&self, limit: Option<u64>) -> Said {
        let count = |n: usize| u64::try_from(n).unwrap_or(u64::MAX);
        let thinking = |block: &Block| if let Block::Thinking(t) = block { t.tokens } else { 0 };
        let own_thinking = self.blocks.iter().map(thinking).sum::<u64>();
        let visible = self.blocks.iter().map(|b| count(b.pieces_in_all())).sum::<u64>();
        let mut usage = self.usage.unwrap_or(Usage {
            input: PLAIN_INPUT,
            output: own_thinking + visible,
            thinking: own_thinking,
            ..Usage::default()
        });
        let mut stop = self.stop.clone();
        let mut left = usize::MAX;
        let mut most_thinking = u64::MAX;
        if let Some(limit) = limit.filter(|limit| !self.ignores_limit && usage.output > *limit) {
            usage.output = limit;
            usage.thinking = usage.thinking.min(limit);
            stop = Stop::Limit;
            most_thinking = usage.thinking;
            left = usize::try_from(limit - usage.thinking).unwrap_or(usize::MAX);
        }
        let mut blocks = Vec::new();
        for block in &self.blocks {
            let mut block = block.clone();
            let most = match &mut block {
                Block::Thinking(own) => {
                    own.tokens = own.tokens.min(most_thinking);
                    0
                }
                other => {
                    let most = other.pieces_in_all().min(left);
                    if most == 0 && left == 0 {
                        continue;
                    }
                    left -= most;
                    most
                }
            };
            blocks.push(Spoken { block, most });
        }
        if limit == Some(0) {
            blocks.clear();
        }
        Said { blocks, usage, stop }
    }
}

/// `usage` in Anthropic's format.
pub(crate) fn anthropic_usage(usage: &Usage) -> Value {
    serde_json::json!({
        "input_tokens": usage.input,
        "cache_creation_input_tokens": usage.write_5m + usage.write_1h,
        "cache_read_input_tokens": usage.read,
        "cache_creation": {
            "ephemeral_5m_input_tokens": usage.write_5m,
            "ephemeral_1h_input_tokens": usage.write_1h,
        },
        "output_tokens": usage.output,
        "output_tokens_details": {"thinking_tokens": usage.thinking},
        "service_tier": "standard",
        "speed": "standard",
        "inference_geo": "global",
    })
}
