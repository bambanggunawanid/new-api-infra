//! One reader for every shape of `usage`, ending in [`blance_money::Usage`], whose four input parts never overlap.

mod keys;
mod write;

use blance_money::{Micros, Price, Usage};
use smallvec::SmallVec;

pub(crate) use keys::{k, step};
pub use write::{chat_usage, messages_usage, responses_usage};

use crate::json::plain_integer;
use crate::json::push::{ITEM, Leaf, Push, Sink};

/// Whose words the numbers are in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// `input_tokens` is only what no cache was involved in.
    Messages,
    /// Also embeddings, and every maker that copies this format.
    Chat,
    /// OpenAI's Responses.
    Responses,
}

/// Entries of `usage.iterations` that are kept one by one. The rest is added to the last.
const ENTRIES: usize = 32;

/// The numbers of one `usage` object as they were sent. `None` means the field was absent or null.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Numbers {
    /// `input_tokens` or `prompt_tokens`.
    input: Option<u64>,
    /// `output_tokens` or `completion_tokens`.
    output: Option<u64>,
    total: Option<u64>,
    /// `cache_read_input_tokens`, `cached_tokens` or `prompt_cache_hit_tokens`.
    read: Option<u64>,
    /// `cache_creation_input_tokens` or `cache_write_tokens`.
    write: Option<u64>,
    /// The part of `write` that is kept for an hour or twelve.
    write_long: Option<u64>,
    thinking: Option<u64>,
}

/// One entry of `usage.iterations`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Entry {
    numbers: Numbers,
    /// The type is there and is not `message`.
    foreign: bool,
}

/// What a provider reported, before it is made one shape.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reported {
    top: Numbers,
    entries: SmallVec<[Entry; 1]>,
}

/// What a request used and how it is priced.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Used {
    /// The numbers for the receipt.
    pub usage: Usage,
    /// Only filled when the provider ran further models inside the request: then each entry has its own price.
    pub parts: Vec<Usage>,
}

impl Used {
    /// The cost. With parts each is priced on its own, and the whole is never cheaper than the numbers on the receipt.
    pub fn cost(&self, price: &Price) -> Micros {
        let parts = self.parts.iter().map(|u| price.cost(u)).fold(Micros::ZERO, Micros::saturating_add);
        let whole = price.cost(&self.usage);
        match price {
            Price::Request { .. } => whole,
            Price::Tokens { .. } => whole.max(parts),
        }
    }

    /// Keeps wrong numbers from doing harm: the input is at most the model's context, the output at most the limit
    /// that was sent plus 1.024.
    #[must_use]
    pub fn clamp(mut self, context_tokens: u64, limit_sent: u64) -> Self {
        let most = limit_sent.saturating_add(SLACK);
        for usage in std::iter::once(&mut self.usage).chain(&mut self.parts) {
            *usage = clamp(*usage, context_tokens, most);
        }
        self
    }
}

impl From<Usage> for Used {
    fn from(usage: Usage) -> Self {
        Self { usage, parts: Vec::new() }
    }
}

/// Providers count a few hidden tokens on top of the limit.
const SLACK: u64 = 1_024;

fn clamp(usage: Usage, context: u64, most: u64) -> Usage {
    // When it has to be cut, the dearest parts go first.
    let mut room = context;
    let mut take = |tokens: u64| {
        let taken = tokens.min(room);
        room -= taken;
        taken
    };
    let read = take(usage.read);
    let input = take(usage.input);
    let write_5m = take(usage.write_5m);
    let write_1h = take(usage.write_1h);
    let output = usage.output.min(most);
    Usage { input, write_5m, write_1h, read, output, thinking: usage.thinking.min(output) }
}

impl Numbers {
    fn is_empty(&self) -> bool {
        self.input.is_none() && self.output.is_none() && self.total.is_none()
    }

    /// Later numbers replace earlier ones; what is absent stays.
    fn replace(&mut self, new: &Self) {
        for (old, new) in [
            (&mut self.input, new.input),
            (&mut self.output, new.output),
            (&mut self.total, new.total),
            (&mut self.read, new.read),
            (&mut self.write, new.write),
            (&mut self.write_long, new.write_long),
            (&mut self.thinking, new.thinking),
        ] {
            *old = new.or(*old);
        }
    }

    fn add(&mut self, new: &Self) {
        for (sum, new) in [
            (&mut self.input, new.input),
            (&mut self.output, new.output),
            (&mut self.total, new.total),
            (&mut self.read, new.read),
            (&mut self.write, new.write),
            (&mut self.write_long, new.write_long),
            (&mut self.thinking, new.thinking),
        ] {
            if let Some(new) = new {
                *sum = Some(sum.unwrap_or(0).saturating_add(new));
            }
        }
    }

    fn usage(&self, shape: Shape, thinking_apart: bool) -> Usage {
        let of = |number: Option<u64>| number.unwrap_or(0);
        let (all_or_plain, read) = (of(self.input), of(self.read));
        let (input, read, write) = match shape {
            Shape::Messages => (all_or_plain, read, of(self.write)),
            // Here the cached parts are inside the input.
            Shape::Chat | Shape::Responses => {
                let read = read.min(all_or_plain);
                let write = of(self.write).min(all_or_plain - read);
                (all_or_plain - read - write, read, write)
            }
        };
        let write_1h = of(self.write_long).min(write);
        let mut output = of(self.output);
        let mut thinking = of(self.thinking);
        if shape == Shape::Chat {
            // Some makers count thinking only in the total.
            let from_total = of(self.total).saturating_sub(all_or_plain);
            thinking = thinking.max(from_total.saturating_sub(output));
            if thinking_apart {
                output = output.saturating_add(of(self.thinking));
            }
            output = output.max(from_total);
        }
        Usage { input, write_5m: write - write_1h, write_1h, read, output, thinking: thinking.min(output) }
    }
}

impl Reported {
    /// Whether the object had any count in it.
    pub fn is_empty(&self) -> bool {
        self.top.is_empty()
    }

    /// Whether it says how much was read.
    pub(crate) const fn has_input(&self) -> bool {
        self.top.input.is_some()
    }

    pub(crate) const fn has_output(&self) -> bool {
        self.top.output.is_some() || self.top.total.is_some()
    }

    /// Takes over a later report. Counts are cumulative, so they are replaced and never added.
    pub(crate) fn update(&mut self, new: Self) {
        self.top.replace(&new.top);
        if !new.entries.is_empty() {
            self.entries = new.entries;
        }
    }

    /// The numbers in our shape. `thinking_apart`: this maker reports thinking next to the output, not inside it.
    pub fn used(&self, shape: Shape, thinking_apart: bool) -> Used {
        let parts = if self.entries.iter().any(|e| e.foreign) {
            self.entries.iter().map(|e| e.numbers.usage(shape, thinking_apart)).collect()
        } else {
            Vec::new()
        };
        Used { usage: self.top.usage(shape, thinking_apart), parts }
    }

    /// Reads a `usage` object.
    pub fn read(json: &[u8]) -> Self {
        struct Whole(Reported);
        impl Sink for Whole {
            fn step(key: &[u8]) -> u8 {
                step(key)
            }
            fn leaf(&mut self, path: &[u8], leaf: Leaf<'_>) {
                self.0.set(path, leaf);
            }
            fn open(&mut self, path: &[u8]) {
                self.0.open(path);
            }
        }
        let (mut push, mut whole) = (Push::default(), Whole(Self::default()));
        push.feed(json, &mut whole);
        whole.0
    }

    /// Takes one value; `path` begins inside the `usage` object.
    pub(crate) fn set(&mut self, path: &[u8], leaf: Leaf<'_>) {
        match path {
            [k::ITERATIONS, ITEM, rest @ ..] => {
                let Some(entry) = self.entries.last_mut() else { return };
                if let ([k::TYPE], Leaf::Text { head, .. }) = (rest, leaf) {
                    entry.foreign |= head != b"message";
                } else {
                    // In the entry that takes all the surplus the numbers add up.
                    let mut one = Numbers::default();
                    one.set(rest, leaf);
                    entry.numbers.add(&one);
                }
            }
            _ => self.top.set(path, leaf),
        }
    }

    /// An object begins; a new entry when it is one of `iterations`.
    pub(crate) fn open(&mut self, path: &[u8]) {
        if matches!(path, [k::ITERATIONS, ITEM]) && self.entries.len() < ENTRIES {
            self.entries.push(Entry::default());
        }
    }
}

impl Numbers {
    fn set(&mut self, path: &[u8], leaf: Leaf<'_>) {
        let Leaf::Number(number) = leaf else { return };
        let number = Some(tokens(number));
        let place = match path {
            [k::INPUT_TOKENS | k::PROMPT_TOKENS] => &mut self.input,
            [k::OUTPUT_TOKENS | k::COMPLETION_TOKENS] => &mut self.output,
            [k::TOTAL_TOKENS] => &mut self.total,
            [k::CACHE_READ | k::CACHED_TOKENS | k::CACHE_HIT] | [k::INPUT_DETAILS, k::CACHED_TOKENS] => &mut self.read,
            [k::CACHE_CREATION_TOKENS] | [k::INPUT_DETAILS, k::CACHE_WRITE] => &mut self.write,
            [k::CACHE_CREATION, k::HOUR] | [k::INPUT_DETAILS, k::WRITE_DETAILS, k::HOURS_12] => &mut self.write_long,
            [k::OUTPUT_DETAILS, k::THINKING_TOKENS] => &mut self.thinking,
            _ => return,
        };
        *place = number;
    }
}

/// Counts are whole numbers, but one maker writes them with a point.
fn tokens(number: &[u8]) -> u64 {
    if let Some(number) = plain_integer(number) {
        return number;
    }
    let float: f64 = std::str::from_utf8(number).ok().and_then(|n| n.parse().ok()).unwrap_or(0.0);
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "the cast stops at the two ends")]
    let whole = float as u64;
    whole
}

/// The answer of a provider's token counter, in either family's shape.
pub fn read_count(body: &[u8]) -> Option<u64> {
    Reported::read(body).top.input
}

#[cfg(test)]
mod tests {
    use blance_money::{LongRates, Rates};
    use proptest::prelude::*;

    use super::*;

    fn used(shape: Shape, json: &str) -> Usage {
        Reported::read(json.as_bytes()).used(shape, false).usage
    }

    #[test]
    fn messages() {
        let json = r#"{"input_tokens":2095,"cache_creation_input_tokens":300,"cache_read_input_tokens":900,
            "cache_creation":{"ephemeral_5m_input_tokens":100,"ephemeral_1h_input_tokens":200},"output_tokens":503,
            "output_tokens_details":{"thinking_tokens":40},"server_tool_use":null,"service_tier":"standard"}"#;
        let wanted = Usage { input: 2095, write_5m: 100, write_1h: 200, read: 900, output: 503, thinking: 40 };
        assert_eq!(used(Shape::Messages, json), wanted);
    }

    #[test]
    fn responses_put_half_an_hour_and_half_a_day_apart() {
        let json = r#"{"input_tokens":12000,"input_tokens_details":{"cached_tokens":4000,"cache_write_tokens":7000,
            "cache_write_tokens_details":{"ttl_30m_tokens":3000,"ttl_12h_tokens":4000}},"output_tokens":86,
            "output_tokens_details":{"reasoning_tokens":64},"total_tokens":12086}"#;
        let wanted = Usage { input: 1000, write_5m: 3000, write_1h: 4000, read: 4000, output: 86, thinking: 64 };
        assert_eq!(used(Shape::Responses, json), wanted);
    }

    #[test]
    fn every_maker_of_chat() {
        for (json, input, read, output, thinking) in [
            // thinking only in the total
            (r#"{"prompt_tokens":15,"completion_tokens":18,"total_tokens":175}"#, 15, 0, 160, 142),
            (r#"{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15,"cached_tokens":4}"#, 6, 4, 5, 0),
            (r#"{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15,"prompt_cache_hit_tokens":7}"#, 3, 7, 5, 0),
            (r#"{"prompt_tokens":10,"completion_tokens":5,"prompt_tokens_details":{"cached_tokens":99}}"#, 0, 10, 5, 0),
            (r#"{"prompt_tokens":2,"total_tokens":2}"#, 2, 0, 0, 0),
            (r#"{"prompt_tokens":2.0,"completion_tokens":-1,"total_tokens":null}"#, 2, 0, 0, 0),
        ] {
            assert_eq!(used(Shape::Chat, json), Usage { input, read, output, thinking, ..Usage::default() }, "{json}");
        }
        let apart = r#"{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15,
            "completion_tokens_details":{"reasoning_tokens":7}}"#;
        assert_eq!(Reported::read(apart.as_bytes()).used(Shape::Chat, true).usage.output, 12);
        assert_eq!(used(Shape::Chat, apart).output, 5);
    }

    #[test]
    fn nothing_is_not_zero() {
        for json in ["null", "{}", r#"{"service_tier":"x"}"#, "[1]", "7"] {
            assert!(Reported::read(json.as_bytes()).is_empty(), "{json}");
        }
        assert!(!Reported::read(br#"{"input_tokens":0}"#).is_empty());
    }

    #[test]
    fn answers_of_the_counters() {
        assert_eq!(read_count(br#"{"input_tokens":2095}"#), Some(2_095));
        assert_eq!(read_count(br#"{"object":"response.input_tokens","input_tokens":11}"#), Some(11));
        assert_eq!(read_count(b"<html>"), None);
    }

    const PRICE: Price = Price::Tokens {
        base: Rates { input: 10, output: 50, write_5m: 12, write_1h: 20, read: 1 },
        long: Some(LongRates {
            over: 1_000,
            rates: Rates { input: 100, output: 500, write_5m: 120, write_1h: 200, read: 10 },
        }),
    };

    #[test]
    fn iterations_count_only_with_a_foreign_entry() {
        let with = |entries: &str| {
            let json = format!(r#"{{"input_tokens":100,"output_tokens":10,"iterations":{entries}}}"#);
            Reported::read(json.as_bytes()).used(Shape::Messages, false)
        };
        for plain in ["null", "[]", r#"[{"type":"message","input_tokens":900,"output_tokens":900}]"#, "[{}]"] {
            assert_eq!(with(plain).parts, [], "{plain}");
            assert_eq!(with(plain).cost(&PRICE).get(), 100 * 10 + 10 * 50);
        }
        let advised = with(
            r#"[{"type":"message","input_tokens":100,"output_tokens":10},
                {"type":"advisor_message","model":"x","input_tokens":2000,"output_tokens":1,"cache_creation":{"ephemeral_1h_input_tokens":0}}]"#,
        );
        // The second entry is a long prompt, the first is not.
        assert_eq!(advised.cost(&PRICE).get(), 1_500 + 2000 * 100 + 500);
        let cheap = with(r#"[{"type":"compaction","input_tokens":1,"output_tokens":0}]"#);
        assert_eq!(cheap.cost(&PRICE).get(), 1_500, "never below the numbers on the receipt");
        assert_eq!(cheap.cost(&Price::Request { each: Micros::new(7) }).get(), 7);
    }

    #[test]
    fn many_iterations_stay_few() {
        let entries = r#"{"type":"x","input_tokens":1},"#.repeat(1000);
        let json = format!(r#"{{"input_tokens":1,"iterations":[{}]}}"#, entries.trim_end_matches(','));
        let used = Reported::read(json.as_bytes()).used(Shape::Messages, false);
        assert_eq!(used.parts.len(), ENTRIES);
        assert_eq!(used.parts.iter().map(|u| u.input).sum::<u64>(), 1000);
    }

    #[test]
    fn wrong_numbers_are_cut() {
        let huge = Usage { input: 900, write_5m: 900, write_1h: 900, read: 900, output: 9_000, thinking: 9_000 };
        let cut = Used { usage: huge, parts: vec![huge] }.clamp(2_000, 100);
        let wanted = Usage { input: 900, write_5m: 200, write_1h: 0, read: 900, output: 1_124, thinking: 1_124 };
        assert_eq!(cut, Used { usage: wanted, parts: vec![wanted] });
        let fine = Usage { input: 1, output: 1_124, ..Usage::default() };
        assert_eq!(Used::from(fine).clamp(2_000, 100).usage, fine);
        assert_eq!(used(Shape::Messages, r#"{"output_tokens":99999999999999999999999999}"#).output, u64::MAX);
    }

    proptest! {
        #[test]
        fn there_and_back(input in 0_u64..1 << 40, a in 0_u64..1 << 40, b in 0_u64..1 << 40, read in 0_u64..1 << 40,
                          output in 0_u64..1 << 40, thought in 0_u64..1 << 40) {
            let usage = Usage { input, write_5m: a, write_1h: b, read, output, thinking: thought.min(output) };
            prop_assert_eq!(used(Shape::Messages, &messages_usage(&usage).to_string()), usage);
            prop_assert_eq!(used(Shape::Responses, &responses_usage(&usage).to_string()), usage);
            // Chat does not know two cache lifetimes.
            let one_write = Usage { write_5m: a + b, write_1h: 0, ..usage };
            prop_assert_eq!(used(Shape::Chat, &chat_usage(&usage).to_string()), one_write);
        }
    }
}
