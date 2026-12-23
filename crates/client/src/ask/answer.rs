use std::collections::VecDeque;

use blance_common::{Id, Ms, Req};
use blance_markdown::Cleaner;
use blance_shapes::StreamReceipt;
use blance_wire::sse::{Event, Reader};
use reqwest::Response;
use reqwest::header::HeaderMap;
use serde_json::Value;
use tokio::time::{Instant, timeout_at};

use super::{Lost, Question, Why};
use crate::Error;
use crate::http::{Caller, Limits, decode, header, refusal, trouble};
use crate::text::short_line;

/// Larger than any event a model sends without tools.
const LARGEST_EVENT: usize = 4 * 1024 * 1024;
/// The longest answer of any model is a few hundred thousand tokens. More than this is not an answer.
const LARGEST_ANSWER: usize = 16 * 1024 * 1024;
/// With all framing, for a stream that never comes to an end.
const LARGEST_STREAM: u64 = 512 * 1024 * 1024;

/// A piece of an answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    /// The next words, free of escape sequences and hidden characters.
    Text(String),
    /// What the model thinks before it answers, where the maker shows it.
    Thinking(String),
    /// The last part. After it comes nothing.
    Done(Box<Finished>),
}

/// How an answer ended normally.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finished {
    pub stop: Stop,
    pub model: String,
    /// All input, cache included.
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// What it cost. Missing when the connection ended before it came: then ask with [`super::cost_of`].
    pub receipt: Option<StreamReceipt>,
}

/// Why the model stopped writing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stop {
    /// It was finished.
    End,
    /// It reached the longest allowed answer.
    Length,
    /// The model declined to go on.
    Refusal,
    /// A reason this program does not know.
    Other(String),
}

impl Stop {
    pub fn parse(text: &str) -> Self {
        match text {
            "end_turn" | "stop_sequence" => Self::End,
            "max_tokens" | "model_context_window_exceeded" => Self::Length,
            "refusal" => Self::Refusal,
            other => Self::Other(short_line(other, 60)),
        }
    }

    /// The name in Anthropic's format, for files and for `--json`.
    pub fn as_str(&self) -> &str {
        match self {
            Self::End => "end_turn",
            Self::Length => "max_tokens",
            Self::Refusal => "refusal",
            Self::Other(text) => text,
        }
    }
}

/// An answer that is arriving. Drop it to stop the model; the server sees the closed connection and charges the question
/// and what was written until then.
pub struct Answer {
    response: Response,
    caller: Caller,
    limits: Limits,
    reader: Reader,
    waiting: VecDeque<Part>,
    text: Cleaner,
    thinking: Cleaner,
    /// The end of the whole answer, whatever arrives.
    end: Instant,
    bytes: u64,
    written: usize,
    sent_at: Ms,
    request: Option<Id<Req>>,
    lowered_to: Option<u64>,
    facts: Facts,
    state: State,
}

/// What the events have said so far.
#[derive(Default)]
struct Facts {
    model: String,
    input: u64,
    output: u64,
    stop: Option<Stop>,
    receipt: Option<StreamReceipt>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Running,
    /// The model has finished; the receipt may still come until this moment.
    Finished(Instant),
    /// The last part or an error was given out.
    Over,
}

impl Answer {
    pub(super) fn new(response: Response, caller: Caller, limits: Limits, question: &Question, sent_at: Ms) -> Self {
        let headers = response.headers();
        let request = request_id(headers);
        if let Some(request) = request {
            caller.http.saw(request);
        }
        let lowered_to = header(headers, "x-blance-max-tokens").and_then(|v| v.parse().ok());
        let lowered_to = lowered_to.filter(|sent: &u64| *sent < question.longest);
        Self {
            response,
            caller,
            limits,
            reader: Reader::new(LARGEST_EVENT),
            waiting: VecDeque::new(),
            text: Cleaner::new(),
            thinking: Cleaner::new(),
            end: Instant::now() + limits.whole_answer,
            bytes: 0,
            written: 0,
            sent_at,
            request,
            lowered_to,
            facts: Facts { model: question.model.clone(), ..Facts::default() },
            state: State::Running,
        }
    }

    /// The number of the request. Keep it: with it the cost can be asked for, whatever happens next.
    pub const fn request_id(&self) -> Option<Id<Req>> {
        self.request
    }

    /// The server allowed a shorter answer than asked for, because the balance or the cap does not cover more.
    pub const fn lowered_to(&self) -> Option<u64> {
        self.lowered_to
    }

    /// When it was sent, by this computer's clock.
    pub const fn sent_at(&self) -> Ms {
        self.sent_at
    }

    /// The next part; `None` after [`Part::Done`]. Dropping the future loses nothing.
    ///
    /// # Errors
    /// The answer ended before the model had finished. What was given out stays true; it may have been charged.
    pub async fn next(&mut self) -> Result<Option<Part>, Box<Lost>> {
        loop {
            if let Some(part) = self.waiting.pop_front() {
                return Ok(Some(part));
            }
            if self.state == State::Over {
                return Ok(None);
            }
            while let Some(event) = self.reader.next() {
                if let Err(why) = self.take(&event) {
                    return Err(self.lost(why));
                }
                if !self.waiting.is_empty() {
                    break;
                }
            }
            if !self.waiting.is_empty() {
                continue;
            }
            if self.is_finished() && self.facts.receipt.is_some() {
                return Ok(Some(self.finish()));
            }
            match self.read().await {
                Ok(true) => continue,
                Ok(false) => {
                    // The end of the stream may complete the last event.
                    self.reader.finish();
                    if let Some(event) = self.reader.next() {
                        if let Err(why) = self.take(&event) {
                            return Err(self.lost(why));
                        }
                        continue;
                    }
                }
                Err(_) if self.is_finished() => {}
                Err(error) => return Err(self.lost(Why::Broken(error))),
            }
            // Without a receipt the answer is still complete.
            if self.is_finished() {
                return Ok(Some(self.finish()));
            }
            let host = self.caller.base.host().to_owned();
            return Err(self.lost(Why::Broken(Error::Broken(host))));
        }
    }

    const fn is_finished(&self) -> bool {
        matches!(self.state, State::Finished(_))
    }

    /// Reads the rest and gives the whole text, for callers that do not show it piece by piece.
    ///
    /// # Errors
    /// As [`Answer::next`], with the text so far.
    pub async fn whole(mut self) -> Result<(String, Finished), (String, Box<Lost>)> {
        let mut text = String::new();
        loop {
            match self.next().await {
                Ok(Some(Part::Text(piece))) => text.push_str(&piece),
                Ok(Some(Part::Thinking(_))) => {}
                Ok(Some(Part::Done(finished))) => return Ok((text, *finished)),
                Ok(None) => return Err((text, self.lost(Why::Broken(Error::Broken(String::new()))))),
                Err(lost) => return Err((text, lost)),
            }
        }
    }

    /// Reads one more piece. `false`: the stream is over.
    async fn read(&mut self) -> Result<bool, Error> {
        let until = match self.state {
            State::Finished(until) => until,
            _ => (Instant::now() + self.limits.silence).min(self.end),
        };
        let piece = timeout_at(until, self.response.chunk())
            .await
            .map_err(|_| Error::Timeout(self.caller.base.host().to_owned()))?
            .map_err(|error| trouble(&error, &self.caller.base))?;
        let Some(piece) = piece else { return Ok(false) };
        self.bytes += piece.len() as u64;
        if self.bytes > LARGEST_STREAM {
            return Err(Error::TooLarge(self.caller.base.host().to_owned()));
        }
        self.reader.push(&piece);
        Ok(true)
    }

    /// Reads one event. When the model has finished, nothing that comes later can spoil the answer, for example half a
    /// receipt.
    fn take(&mut self, event: &Event) -> Result<(), Why> {
        let read = self.understand(event);
        if self.is_finished() { Ok(()) } else { read }
    }

    fn understand(&mut self, event: &Event) -> Result<(), Why> {
        let host = || self.caller.base.host().to_owned();
        if event.too_large {
            return Err(Why::Broken(Error::TooLarge(host())));
        }
        let value: Value = serde_json::from_str(&event.data)
            .map_err(|_| Why::Broken(Error::Unexpected { host: host(), what: "an event is not JSON" }))?;
        match value["type"].as_str().unwrap_or(&event.name) {
            "message_start" => {
                let message = &value["message"];
                if let Some(model) = message["model"].as_str() {
                    self.facts.model = short_line(model, 100);
                }
                self.facts.read_usage(&message["usage"]);
            }
            "content_block_start" => {
                self.write(value["content_block"]["text"].as_str())?;
            }
            "content_block_delta" => {
                self.write(value["delta"]["text"].as_str())?;
                self.think(value["delta"]["thinking"].as_str())?;
            }
            "message_delta" => {
                if let Some(stop) = value["delta"]["stop_reason"].as_str() {
                    self.facts.stop = Some(Stop::parse(stop));
                }
                self.facts.read_usage(&value["usage"]);
            }
            "message_stop" => {
                self.state = State::Finished((Instant::now() + self.limits.receipt).min(self.end));
            }
            StreamReceipt::EVENT => {
                self.facts.receipt = decode(event.data.as_bytes(), &self.caller.base).ok();
            }
            "error" => {
                let refused = refusal(200, &HeaderMap::new(), event.data.as_bytes(), &self.caller.base);
                self.request = self.request.or(refused.request_id);
                return Err(Why::Stopped(Box::new(refused)));
            }
            // `ping`, and whatever a newer server sends.
            _ => {}
        }
        Ok(())
    }

    fn write(&mut self, piece: Option<&str>) -> Result<(), Why> {
        let Some(piece) = piece else { return Ok(()) };
        self.room_for(piece)?;
        let mut out = String::with_capacity(piece.len());
        self.text.push(piece, &mut out);
        if !out.is_empty() {
            self.waiting.push_back(Part::Text(out));
        }
        Ok(())
    }

    fn think(&mut self, piece: Option<&str>) -> Result<(), Why> {
        let Some(piece) = piece else { return Ok(()) };
        self.room_for(piece)?;
        let mut out = String::with_capacity(piece.len());
        self.thinking.push(piece, &mut out);
        if !out.is_empty() {
            self.waiting.push_back(Part::Thinking(out));
        }
        Ok(())
    }

    fn room_for(&mut self, piece: &str) -> Result<(), Why> {
        self.written = self.written.saturating_add(piece.len());
        if self.written > LARGEST_ANSWER {
            return Err(Why::Broken(Error::TooLarge(self.caller.base.host().to_owned())));
        }
        Ok(())
    }

    fn finish(&mut self) -> Part {
        self.state = State::Over;
        let facts = std::mem::take(&mut self.facts);
        let receipt = facts.receipt;
        Part::Done(Box::new(Finished {
            stop: facts.stop.unwrap_or(Stop::End),
            model: facts.model,
            input_tokens: receipt.as_ref().map_or(facts.input, |r| r.input_tokens),
            output_tokens: receipt.as_ref().map_or(facts.output, |r| r.output_tokens),
            receipt,
        }))
    }

    fn lost(&mut self, why: Why) -> Box<Lost> {
        self.state = State::Over;
        Box::new(Lost::new(self.facts.model.clone(), self.sent_at, self.request, why))
    }
}

impl Facts {
    /// Later numbers replace earlier ones, they are never added (20-relay 5.7).
    fn read_usage(&mut self, usage: &Value) {
        let count = |name: &str| usage[name].as_u64();
        if let Some(input) = count("input_tokens") {
            self.input = input
                .saturating_add(count("cache_creation_input_tokens").unwrap_or(0))
                .saturating_add(count("cache_read_input_tokens").unwrap_or(0));
        }
        if let Some(output) = count("output_tokens") {
            self.output = output;
        }
    }
}

fn request_id(headers: &HeaderMap) -> Option<Id<Req>> {
    header(headers, "x-request-id").or_else(|| header(headers, "request-id"))?.parse().ok()
}
