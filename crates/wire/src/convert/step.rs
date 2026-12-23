//! What an answer consists of, without the words of either family. Readers turn events into steps, writers turn steps
//! into frames or into one body.

use std::fmt::Write as _;

use blance_money::Usage;

use super::OUR_SIGNATURE;

/// Why the model stopped.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Stop {
    #[default]
    Done,
    Tool,
    Limit,
    Refusal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step<'a> {
    /// The answer begins. The id has no prefix.
    Start {
        id: &'a str,
    },
    /// A block of text begins.
    TextStart,
    Text(&'a str),
    Refusal(&'a str),
    ThinkingStart,
    Thinking(&'a str),
    Signature(&'a str),
    ToolStart {
        id: &'a str,
        name: &'a str,
    },
    /// A piece of the JSON of a tool's input.
    Arguments(&'a str),
    /// The block that began last is over.
    BlockEnd,
    /// Nothing to show, but the provider is alive.
    Alive,
    Stop {
        stop: Stop,
        explanation: Option<&'a str>,
    },
    /// The answer is complete. By now the usage is final.
    End,
}

pub(super) trait Writer {
    fn step(&mut self, step: Step<'_>, usage: &Usage);
}

/// The part of an id after its prefix: `msg_01A` and `resp_01A` give `01A`.
pub(super) fn bare_id(id: &str) -> &str {
    id.strip_prefix("msg_").or_else(|| id.strip_prefix("resp_")).unwrap_or(id)
}

/// Puts OpenAI's encrypted reasoning into the signature of a thinking block. Clients send thinking blocks back
/// unchanged, so the reasoning comes back with the next request and core has to remember nothing.
pub(super) fn seal_signature(id: &str, sealed: &str) -> String {
    let mut out = String::with_capacity(OUR_SIGNATURE.len() + id.len() * 2 + 1 + sealed.len());
    out.push_str(OUR_SIGNATURE);
    for byte in id.bytes() {
        let _ = write!(out, "{byte:02x}");
    }
    out.push('.');
    out.push_str(sealed);
    out
}

/// The id and the encrypted reasoning from such a signature. `None` for a signature of Anthropic's.
pub(super) fn open_signature(signature: &str) -> Option<(String, &str)> {
    let (id, sealed) = signature.strip_prefix(OUR_SIGNATURE)?.split_once('.')?;
    let (pairs, rest) = id.as_bytes().as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    let digit = |b: u8| char::from(b).to_digit(16).and_then(|d| u8::try_from(d).ok());
    let bytes: Option<Vec<u8>> = pairs.iter().map(|[a, b]| Some(digit(*a)? << 4 | digit(*b)?)).collect();
    Some((String::from_utf8(bytes?).ok()?, sealed))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    proptest! {
        #[test]
        fn a_sealed_signature_opens(id in ".{0,40}", sealed in "[A-Za-z0-9+/=.]{0,60}") {
            let signature = seal_signature(&id, &sealed);
            prop_assert_eq!(open_signature(&signature), Some((id, sealed.as_str())));
        }

        #[test]
        fn other_signatures_do_not(signature in ".{0,40}") {
            prop_assume!(!signature.starts_with(OUR_SIGNATURE));
            prop_assert_eq!(open_signature(&signature), None);
        }
    }

    #[test]
    fn damaged_ones_do_not_open() {
        for signature in ["bl1.", "bl1.7.x", "bl1.zz.x", "bl1.ff.x", "bl1.7273"] {
            assert_eq!(open_signature(signature), None, "{signature}");
        }
        assert_eq!((bare_id("msg_1"), bare_id("resp_1"), bare_id("x_1")), ("1", "1", "x_1"));
    }
}
