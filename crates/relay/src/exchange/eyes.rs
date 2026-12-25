//! Watches the answer of a provider while it passes: what it says about usage, how it ends, and what of it the customer
//! gets.

use blance_wire::convert::{AnswerConverter, ChatOptions, TooLarge};
use blance_wire::error::LastResponse;
use blance_wire::tap::{Seen, Tap};
use blance_wire::usage::Used;
use blance_wire::{Endpoint, HideUsage};
use bytes::{Bytes, BytesMut};

use super::whole::{Whole, read};
use crate::route::Way;

pub(super) enum Eyes {
    /// The bytes pass as they are.
    Native {
        tap: Box<Tap>,
        /// The customer did not ask for the numbers, so the chunk with them is taken out again.
        hide: Option<Box<HideUsage>>,
        whole: Whole,
        is_chat: bool,
    },
    /// The other family's format is written anew.
    Converted(Box<AnswerConverter>),
}

/// How the customer wants the answer.
pub(super) struct Wanted {
    pub endpoint: Endpoint,
    pub way: Way,
    /// The name that was asked for.
    pub model: String,
    pub stream: bool,
    pub include_usage: bool,
    /// Seconds since 1970.
    pub now: u64,
    pub thinking_apart: bool,
}

impl Eyes {
    pub fn new(wanted: Wanted) -> Self {
        let Wanted { endpoint, way, model, stream, include_usage, now, thinking_apart } = wanted;
        match way {
            Way::Native => {
                let is_chat = endpoint == Endpoint::Chat;
                let hide = (is_chat && stream && !include_usage).then(Box::default);
                let tap = Box::new(Tap::new(endpoint, stream).thinking_apart(thinking_apart));
                Self::Native { tap, hide, whole: Whole::default(), is_chat }
            }
            Way::ChatToMessages => {
                let options = ChatOptions { model, created: now, stream, include_usage };
                Self::Converted(Box::new(AnswerConverter::messages_to_chat(options)))
            }
            Way::MessagesToResponses => {
                Self::Converted(Box::new(AnswerConverter::responses_to_messages(model, stream)))
            }
        }
    }

    /// Takes a piece of the provider's stream and gives what the customer may have of it.
    pub fn see(&mut self, piece: Bytes) -> Result<Bytes, TooLarge> {
        match self {
            Self::Native { tap, hide, whole, .. } => {
                let end = read(tap, &piece);
                let kept =
                    if tap.seen().error.is_some() { whole.before_error(&piece, end) } else { whole.pass(piece, end) };
                Ok(hide.as_mut().map_or_else(|| kept.clone(), |hide| hide.push(&kept)))
            }
            Self::Converted(converter) => converter.push(&piece),
        }
    }

    /// The provider's stream is over. Gives what was still held back of a complete answer.
    pub fn finish(&mut self) -> Result<Bytes, TooLarge> {
        match self {
            Self::Native { tap, hide, whole, is_chat } => {
                tap.finish();
                let is_complete = tap.seen().complete(*is_chat);
                let last = whole.finish(is_complete);
                let Some(hide) = hide.as_mut().filter(|_| is_complete) else { return Ok(last) };
                let mut out = BytesMut::from(hide.push(&last));
                out.extend_from_slice(&hide.finish());
                Ok(out.freeze())
            }
            Self::Converted(converter) => converter.finish(),
        }
    }

    /// Reads a whole answer in the provider's own format.
    pub fn read(&mut self, body: &[u8]) {
        if let Self::Native { tap, .. } = self {
            tap.feed(body);
            tap.finish();
        }
    }

    /// The converted answer in one piece.
    pub fn take_body(&mut self) -> Option<Bytes> {
        match self {
            Self::Native { .. } => None,
            Self::Converted(converter) => converter.take_body(),
        }
    }

    pub fn seen(&self) -> &Seen {
        match self {
            Self::Native { tap, .. } => tap.seen(),
            Self::Converted(converter) => converter.seen(),
        }
    }

    pub fn used(&self) -> Option<Used> {
        match self {
            Self::Native { tap, .. } => tap.used(),
            Self::Converted(converter) => converter.used(),
        }
    }

    /// Whether the answer has reached its normal end.
    pub fn is_complete(&self) -> bool {
        // Some makers of the Chat format leave out the end marker.
        let is_chat = matches!(self, Self::Native { is_chat: true, .. });
        self.seen().complete(is_chat)
    }

    /// Whether a sign of life may be written now without falling into the middle of an event.
    pub fn is_between_events(&self) -> bool {
        match self {
            Self::Native { whole, .. } => whole.is_between_events(),
            // A converter only gives whole events.
            Self::Converted(_) => true,
        }
    }

    /// What the last frame of a broken `/v1/responses` stream repeats.
    pub fn last_response(&self) -> LastResponse {
        match self {
            Self::Native { tap, .. } => tap.last_response(),
            Self::Converted(_) => LastResponse::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eyes(endpoint: Endpoint, include_usage: bool) -> Eyes {
        Eyes::new(Wanted {
            endpoint,
            way: Way::Native,
            model: "m".to_owned(),
            stream: true,
            include_usage,
            now: 0,
            thinking_apart: false,
        })
    }

    #[test]
    fn relay_5_8_an_error_event_of_the_provider_never_passes_and_what_stood_before_it_does() {
        let good = "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"no error here\"}}\n\n";
        let bad = "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"api_error\",\"message\":\"pod 10.0.3.17 of org-Owner1234567\"}}\n\n";
        for end in ["\n", "\r\n"] {
            let (good, bad) = (good.replace('\n', end), bad.replace('\n', end));
            let mut eyes = eyes(Endpoint::Messages, false);
            assert_eq!(eyes.see(good.clone().into()).unwrap(), good, "the word alone is no error");
            assert_eq!(eyes.see(format!("{good}{bad}").into()).unwrap(), good);
            assert!(eyes.seen().error.is_some());
        }
    }

    #[test]
    fn the_numbers_pass_only_when_they_were_asked_for() {
        let text =
            "data: {\"choices\":[{\"delta\":{\"content\":\"a\"},\"finish_reason\":\"stop\"}],\"usage\":null}\n\n";
        let numbers = "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":1}}\n\n";
        for asked in [true, false] {
            let mut eyes = eyes(Endpoint::Chat, asked);
            let mut out = eyes.see(text.into()).unwrap().to_vec();
            out.extend_from_slice(&eyes.see(numbers.into()).unwrap());
            assert!(!eyes.seen().ended && eyes.is_complete(), "a finish reason is enough without [DONE]");
            out.extend_from_slice(&eyes.finish().unwrap());
            let wanted = if asked { format!("{text}{numbers}") } else { text.to_owned() };
            assert_eq!(String::from_utf8(out).unwrap(), wanted);
            assert_eq!(eyes.used().unwrap().usage.input, 5);
        }
    }
}
