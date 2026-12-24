//! What a request costs, however it ends: the table of 10-money 3.3 as one function over facts.

use blance_money::Usage;
use blance_shapes::RequestState;

use crate::tap::{Seen, Written};
use crate::usage::Used;

/// Refusals that Anthropic does not bill when they come before any output. `null` stands for no category. The list can
/// change, so it is a setting and this is its first value.
pub const FREE_REFUSALS: [&str; 4] = ["cyber", "cryptanalysis", "general_harms", "null"];

/// How a request ended, as the relay knows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// The answer reached its normal end.
    Complete,
    /// The customer closed the connection.
    CustomerLeft,
    /// Ended by us or on request.
    Stopped,
    /// The provider answered with an error, ended the stream early or was never reached.
    ProviderFailed,
    /// The provider counted more input than the credit covers, and the call was cancelled at its start.
    OverReserved,
    /// Our own server died with the request.
    Lost,
}

/// The state that is stored with a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// The answer is complete.
    Ok,
    /// The customer left.
    Left,
    /// Ended by us or on request.
    Stopped,
    /// The provider broke off in the middle of the answer.
    Cut,
    /// The provider gave nothing.
    Failed,
    /// Our own server died.
    Lost,
}

impl State {
    /// The word in `requests.state`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Left => "left",
            Self::Stopped => "stopped",
            Self::Cut => "cut",
            Self::Failed => "failed",
            Self::Lost => "lost",
        }
    }
}

impl From<State> for RequestState {
    fn from(state: State) -> Self {
        match state {
            State::Ok => Self::Ok,
            State::Left => Self::Left,
            State::Stopped => Self::Stopped,
            State::Cut => Self::Cut,
            State::Failed => Self::Failed,
            State::Lost => Self::Lost,
        }
    }
}

/// Everything the cost depends on.
#[derive(Clone, Debug)]
pub struct Facts<'a> {
    /// How it ended.
    pub ending: Ending,
    /// The request went out to the provider.
    pub sent: bool,
    /// What the answer has said, from the tap or the converter.
    pub seen: &'a Seen,
    /// What the provider reported, from the tap.
    pub reported: Option<Used>,
    /// The provider's own count if one was made, else [`crate::bound::own_input`].
    pub own_input: u64,
    /// The model may have thought without showing it.
    pub may_think: bool,
    /// Whole seconds since the request was sent.
    pub seconds: u64,
    /// `models.min_tokens_per_s`
    pub min_tokens_per_s: u64,
    /// `models.context_tokens`
    pub context_tokens: u64,
    /// `requests.limit_sent`
    pub limit_sent: u64,
    /// The setting that begins as [`FREE_REFUSALS`].
    pub free_refusals: &'a [&'a str],
}

/// What is wrong with the numbers of a provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doubt {
    /// A complete answer came without them, so our own count is charged.
    Missing,
    /// They say 0 for a request or an answer that is not empty. What they say is charged.
    Nothing,
    /// They are above what the model can read, or above the limit it was given. Only what is possible is charged.
    TooMuch,
}

/// What is charged and stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verdict {
    /// The state of the request.
    pub state: State,
    /// What is charged.
    pub used: Used,
    /// At least one of the numbers is our own and not the provider's.
    pub estimated: bool,
    /// The operator should hear about the numbers of this provider.
    pub doubt: Option<Doubt>,
    /// The provider refused the request and does not bill it.
    pub free_refusal: bool,
}

/// Decides what a request used.
pub fn settle(facts: &Facts<'_>) -> Verdict {
    let state = match facts.ending {
        Ending::Complete => State::Ok,
        Ending::CustomerLeft => State::Left,
        Ending::Stopped | Ending::OverReserved => State::Stopped,
        Ending::ProviderFailed if facts.seen.delivered() => State::Cut,
        Ending::ProviderFailed => State::Failed,
        Ending::Lost => State::Lost,
    };
    let nothing = |free_refusal| Verdict { state, used: Used::default(), estimated: false, doubt: None, free_refusal };
    let charged = facts.sent && !matches!(state, State::Failed | State::Lost) && facts.ending != Ending::OverReserved;
    if !charged {
        return nothing(false);
    }
    if is_free_refusal(facts) {
        return nothing(true);
    }

    let reported = facts.reported.clone();
    if let Some(told) = reported.clone().filter(|_| facts.seen.usage_is_final) {
        let (input, output) = (told.usage.total_input(), told.usage.output);
        let used = told.clamp(facts.context_tokens, facts.limit_sent);
        let doubt = if used.usage.total_input() < input || used.usage.output < output {
            Some(Doubt::TooMuch)
        } else if (input == 0 && facts.own_input > 0) || (output == 0 && facts.seen.written.any()) {
            Some(Doubt::Nothing)
        } else {
            None
        };
        return Verdict { state, used, estimated: false, doubt, free_refusal: false };
    }
    // From here on the provider has not said how much it wrote in the end.
    let own = own_output(facts);
    let mut used = reported.unwrap_or_default();
    if !facts.seen.input_reported() {
        used.usage.input = facts.own_input;
    }
    if own.output > used.usage.output {
        used.usage.output = own.output;
        used.usage.thinking = used.usage.thinking.max(own.thinking);
    }
    let used = used.clamp(facts.context_tokens, facts.limit_sent);
    let doubt = (facts.ending == Ending::Complete).then_some(Doubt::Missing);
    Verdict { state, used, estimated: true, doubt, free_refusal: false }
}

fn is_free_refusal(facts: &Facts<'_>) -> bool {
    let seen = facts.seen;
    let category = seen.refusal_category.as_deref().unwrap_or("null");
    seen.stop_reason.as_deref() == Some("refusal") && !seen.delivered() && facts.free_refusals.contains(&category)
}

/// Our own count of the output, hidden thinking included. Never above the limit that was sent.
fn own_output(facts: &Facts<'_>) -> Usage {
    let written = &facts.seen.written;
    let visible = written.text.div_ceil(4).saturating_add(written.tool_json.div_ceil(3));
    let hidden = hidden_thinking(written);
    // Thinking that was shown is encrypted in the signature as well, so only the larger of the two counts.
    let thinking = written.thinking.div_ceil(4).max(hidden);
    let mut output = visible.saturating_add(thinking);
    let mut thinking = thinking;
    if facts.may_think && !facts.seen.output_reported() && hidden == 0 {
        // Nobody says anything about the thinking. The model has worked at least at this speed.
        let least = facts.seconds.saturating_mul(facts.min_tokens_per_s);
        if least > output {
            thinking = thinking.saturating_add(least - output);
            output = least;
        }
    }
    let output = output.min(facts.limit_sent);
    Usage { output, thinking: thinking.min(output), ..Usage::default() }
}

/// Thinking that is billed and not shown: the provider's own guess, or the size of what it encrypted.
pub fn hidden_thinking(written: &Written) -> u64 {
    if written.estimated_tokens > 0 {
        return written.estimated_tokens;
    }
    written.signature.saturating_add(written.encrypted).div_ceil(6)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Endpoint;
    use crate::tap::Tap;

    const START: &str = r#"data: {"type":"message_start","message":{"usage":{"input_tokens":500,"output_tokens":1}}}

"#;
    const TEXT: &str = r#"data: {"type":"content_block_delta","delta":{"text":"twelve bytes"}}

"#;
    const MIDDLE: &str = r#"data: {"type":"message_delta","delta":{"stop_reason":null},"usage":{"output_tokens":12}}

"#;
    const END: &str = r#"data: {"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":70}}

data: {"type":"message_stop"}

"#;

    fn tap(endpoint: Endpoint, stream: &str) -> Tap {
        let mut tap = Tap::new(endpoint, true);
        tap.feed(stream.as_bytes());
        tap.finish();
        tap
    }

    fn facts(ending: Ending, tap: &Tap) -> Facts<'_> {
        Facts {
            ending,
            sent: true,
            seen: tap.seen(),
            reported: tap.used(),
            own_input: 333,
            may_think: false,
            seconds: 10,
            min_tokens_per_s: 30,
            context_tokens: 200_000,
            limit_sent: 1_000,
            free_refusals: &FREE_REFUSALS,
        }
    }

    /// state, input, output, estimated
    fn end(ending: Ending, stream: &str) -> (State, u64, u64, bool) {
        let tap = tap(Endpoint::Messages, stream);
        let verdict = settle(&facts(ending, &tap));
        assert_eq!(verdict.doubt == Some(Doubt::Missing), ending == Ending::Complete && verdict.estimated);
        (verdict.state, verdict.used.usage.total_input(), verdict.used.usage.output, verdict.estimated)
    }

    #[test]
    fn every_row_of_the_table() {
        let all = [START, TEXT, END].concat();
        let begun = [START, TEXT].concat();
        use Ending::{Complete, CustomerLeft, Lost, OverReserved, ProviderFailed, Stopped as WeStopped};
        use State::{Cut, Failed, Left, Lost as Gone, Ok, Stopped};
        for (ending, stream, wanted) in [
            // normal end with numbers
            (Complete, all.as_str(), (Ok, 500, 70, false)),
            // complete answer without numbers
            (Complete, "data: {\"type\":\"message_stop\"}\n\n", (Ok, 333, 0, true)),
            (Complete, TEXT, (Ok, 333, 3, true)),
            // ended early, the input is known
            (CustomerLeft, begun.as_str(), (Left, 500, 3, true)),
            (WeStopped, begun.as_str(), (Stopped, 500, 3, true)),
            (ProviderFailed, begun.as_str(), (Cut, 500, 3, true)),
            (CustomerLeft, START, (Left, 500, 1, true)),
            // ended early, nothing is known
            (CustomerLeft, "", (Left, 333, 0, true)),
            (WeStopped, TEXT, (Stopped, 333, 3, true)),
            (ProviderFailed, TEXT, (Cut, 333, 3, true)),
            // numbers in the middle of a stream are not the last word
            (CustomerLeft, MIDDLE, (Left, 333, 12, true)),
            // the numbers came after the customer had left
            (CustomerLeft, all.as_str(), (Left, 500, 70, false)),
            // the provider failed before the first content
            (ProviderFailed, START, (Failed, 0, 0, false)),
            (ProviderFailed, "", (Failed, 0, 0, false)),
            (OverReserved, START, (Stopped, 0, 0, false)),
            (Lost, all.as_str(), (Gone, 0, 0, false)),
        ] {
            assert_eq!(end(ending, stream), wanted, "{ending:?} {stream}");
        }
    }

    #[test]
    fn a_request_that_never_left_costs_nothing() {
        let tap = tap(Endpoint::Messages, "");
        for ending in [Ending::CustomerLeft, Ending::Stopped, Ending::ProviderFailed] {
            let verdict = settle(&Facts { sent: false, ..facts(ending, &tap) });
            assert_eq!((verdict.used, verdict.estimated), (Used::default(), false));
        }
    }

    #[test]
    fn refusals_follow_the_list() {
        let refusal = |category: &str, before: &str| {
            let end = format!(
                "{before}data: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"refusal\",\"stop_details\":{{\"category\":{category}}}}},\"usage\":{{\"output_tokens\":5}}}}\n\n"
            );
            let tap = tap(Endpoint::Messages, &[START, &end].concat());
            let verdict = settle(&facts(Ending::Complete, &tap));
            assert_eq!(verdict.state, State::Ok);
            assert_eq!(verdict.free_refusal, verdict.used == Used::default());
            verdict.free_refusal
        };
        for free in ["\"cyber\"", "\"cryptanalysis\"", "\"general_harms\"", "null"] {
            assert!(refusal(free, ""), "{free}");
            assert!(!refusal(free, TEXT), "{free} partway is billed");
        }
        for billed in ["\"bio\"", "\"frontier_llm\"", "\"reasoning_extraction\"", "\"something new\""] {
            assert!(!refusal(billed, ""), "{billed}");
        }
    }

    #[test]
    fn hidden_thinking_is_counted() {
        let estimates = r#"data: {"type":"content_block_delta","delta":{"thinking":"","estimated_tokens":400}}

data: {"type":"content_block_delta","delta":{"signature":"123456789012"}}

"#;
        let signature = r#"data: {"type":"content_block_delta","delta":{"thinking":"shown","signature":"123456789012"}}

"#;
        for (thinking, tokens) in [(estimates, 400), (signature, 2)] {
            let tap = tap(Endpoint::Messages, &[START, thinking, TEXT].concat());
            let usage = settle(&facts(Ending::CustomerLeft, &tap)).used.usage;
            assert_eq!((usage.output, usage.thinking), (tokens + 3, tokens));
        }
        let sealed = r#"data: {"type":"response.output_item.done","item":{"type":"reasoning","encrypted_content":"123456789012"}}

"#;
        let tap = tap(Endpoint::Responses, sealed);
        assert_eq!(settle(&facts(Ending::Stopped, &tap)).used.usage.output, 2);
    }

    #[test]
    fn silence_has_a_price_when_the_model_may_think() {
        let nothing = tap(Endpoint::Responses, "");
        let thinking = Facts { may_think: true, ..facts(Ending::CustomerLeft, &nothing) };
        let usage = settle(&thinking).used.usage;
        assert_eq!((usage.input, usage.output, usage.thinking), (333, 300, 300));
        // Never more than the limit.
        assert_eq!(settle(&Facts { seconds: 100_000, ..thinking }).used.usage.output, 1_000);
        // The first event of the Messages format always counts 1. As soon as the provider has really counted, the clock
        // does not matter.
        for (stream, output) in [(START, 300), (MIDDLE, 12)] {
            let begun = tap(Endpoint::Messages, stream);
            let usage = settle(&Facts { may_think: true, ..facts(Ending::CustomerLeft, &begun) }).used.usage;
            assert_eq!(usage.output, output, "{stream}");
        }
        let zero = "data: {\"choices\":[{\"delta\":{}}],\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":0}}\n\n";
        let usage =
            settle(&Facts { may_think: true, ..facts(Ending::CustomerLeft, &tap(Endpoint::Chat, zero)) }).used.usage;
        assert_eq!((usage.input, usage.output), (5, 300));
    }

    #[test]
    fn wrong_numbers_are_cut() {
        let huge = r#"data: {"type":"message_delta","usage":{"input_tokens":99999999,"output_tokens":99999999},"delta":{"stop_reason":"end_turn"}}

"#;
        assert_eq!(end(Ending::Complete, huge), (State::Ok, 200_000, 2_024, false));
    }

    #[test]
    fn par_283_numbers_that_cannot_be_true_are_doubted() {
        let numbers = |input: u64, output: u64| {
            format!(
                "data: {{\"type\":\"message_delta\",\"usage\":{{\"input_tokens\":{input},\"output_tokens\":{output}}},\"delta\":{{\"stop_reason\":\"end_turn\"}}}}\n\n"
            )
        };
        for (before, numbers, doubt) in [
            (TEXT, numbers(500, 3), None),
            (TEXT, numbers(0, 3), Some(Doubt::Nothing)),
            (TEXT, numbers(500, 0), Some(Doubt::Nothing)),
            // An answer without a word may cost nothing.
            ("", numbers(500, 0), None),
            (TEXT, numbers(200_001, 3), Some(Doubt::TooMuch)),
            // The limit is 1.000, and makers count a few hidden tokens on top of it.
            (TEXT, numbers(500, 2_024), None),
            (TEXT, numbers(500, 2_025), Some(Doubt::TooMuch)),
        ] {
            let tap = tap(Endpoint::Messages, &[before, &numbers].concat());
            let verdict = settle(&facts(Ending::Complete, &tap));
            assert_eq!((verdict.doubt, verdict.estimated), (doubt, false), "{numbers}");
        }
        let tap = tap(Endpoint::Messages, &[TEXT, "data: {\"type\":\"message_stop\"}\n\n"].concat());
        assert_eq!(settle(&facts(Ending::Complete, &tap)).doubt, Some(Doubt::Missing));
        assert_eq!(settle(&facts(Ending::CustomerLeft, &tap)).doubt, None, "nobody waited for them");
    }

    #[test]
    fn the_states_are_those_of_the_database() {
        let all = [State::Ok, State::Left, State::Stopped, State::Cut, State::Failed, State::Lost];
        for state in all {
            assert_eq!(RequestState::from(state).as_str(), state.as_str());
        }
        // Every state but the one before the end.
        assert_eq!(all.len() + 1, RequestState::ALL.len());
    }
}
