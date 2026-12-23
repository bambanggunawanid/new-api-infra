use super::refusal::Fault;
use crate::Endpoint;

/// What the scanner does with a field at the top. `null` always means "not there".
#[derive(Clone, Copy, Debug)]
pub(super) enum Rule {
    /// Passed on without a look.
    Pass,
    /// Read when the whole body is known.
    Model,
    Stream,
    Limit,
    CacheControl,
    /// Text or content blocks.
    System,
    Conversation,
    Tools,
    Thinking,
    ContextManagement,
    /// One of these strings; everything else is refused.
    OneOf(&'static [&'static str], &'static str),
    /// Must be `false`.
    MustBeFalse(&'static str),
    /// Must be 1.
    MustBeOne,
    /// Must be `["text"]`.
    OnlyText,
    /// An object with only these keys.
    Only(&'static [&'static str]),
    CacheOptions,
    CacheRetention,
    StreamOptions,
    /// `reasoning` of Responses.
    ReasoningObject,
    /// `reasoning_effort` of Chat.
    Effort,
    Instructions,
    /// Holds a schema, which the provider bills as input.
    Format,
    /// `output_config` of the Messages format, with a schema under `format`.
    OutputConfig,
    /// `text` of Responses, with a schema under `format`.
    TextOptions,
    /// `input` of embeddings.
    Embed,
    /// Walked only for references to stored files.
    Loose,
    /// Not offered, with the reason.
    Refused(&'static str),
    /// Not offered, but an empty list does nothing.
    RefusedUnlessEmpty(&'static str),
}

use Rule::{
    CacheControl, CacheOptions, CacheRetention, ContextManagement, Conversation, Effort, Embed, Format, Instructions,
    Limit, Loose, Model, MustBeFalse, MustBeOne, OneOf, Only, OnlyText, OutputConfig, Pass, ReasoningObject, Refused,
    RefusedUnlessEmpty, Stream, StreamOptions, System, TextOptions, Thinking, Tools,
};

type Table = &'static [(&'static str, Rule)];

const SEVERAL_MODELS: &str = "It can run further models inside one request, and their cost has no upper limit.";
const STORED: &str = "Stored objects belong to all customers of this service together. Send the content itself.";
const MCP: &str = "The provider would call the server itself, as often as it wants, inside one request.";

const MESSAGES: Table = &[
    ("model", Model),
    ("messages", Conversation),
    ("max_tokens", Limit),
    ("stream", Stream),
    ("system", System),
    ("tools", Tools),
    ("thinking", Thinking),
    ("cache_control", CacheControl),
    ("context_management", ContextManagement),
    ("speed", OneOf(&["standard"], "Only the standard speed is offered.")),
    ("inference_geo", OneOf(&["global"], "Only \"global\" is offered.")),
    ("tool_choice", Pass),
    ("output_config", OutputConfig),
    ("output_format", Format),
    ("metadata", Pass),
    ("safeguards", Pass),
    ("diagnostics", Pass),
    ("stop_sequences", Pass),
    ("service_tier", Pass),
    ("temperature", Pass),
    ("top_p", Pass),
    ("top_k", Pass),
    ("container", Refused(STORED)),
    ("mcp_servers", RefusedUnlessEmpty(MCP)),
    ("fallbacks", RefusedUnlessEmpty(SEVERAL_MODELS)),
    ("fallback_credit_token", Refused(SEVERAL_MODELS)),
    ("compaction", Refused(SEVERAL_MODELS)),
    ("thread", Refused(STORED)),
    ("resumption", Refused(STORED)),
    ("billing_policy", Refused("This service pays the provider.")),
];

const CHAT: Table = &[
    ("model", Model),
    ("messages", Conversation),
    ("max_completion_tokens", Limit),
    ("max_tokens", Limit),
    ("stream", Stream),
    ("stream_options", StreamOptions),
    ("tools", Tools),
    ("tool_choice", Pass),
    ("parallel_tool_calls", Pass),
    ("response_format", Format),
    ("reasoning_effort", Effort),
    ("verbosity", Pass),
    ("temperature", Pass),
    ("top_p", Pass),
    ("frequency_penalty", Pass),
    ("presence_penalty", Pass),
    ("logit_bias", Pass),
    ("n", MustBeOne),
    ("stop", Pass),
    ("seed", Pass),
    ("logprobs", Pass),
    ("top_logprobs", Pass),
    ("service_tier", OneOf(&["auto", "default"], "Only the default service tier is offered.")),
    ("prompt_cache_key", Pass),
    ("prompt_cache_options", CacheOptions),
    ("prompt_cache_retention", CacheRetention),
    ("safety_identifier", Pass),
    ("user", Pass),
    ("store", Pass),
    ("metadata", Pass),
    ("modalities", OnlyText),
    ("audio", Refused("Only text output is offered.")),
    ("prediction", Refused("")),
    ("moderation", Refused("")),
    ("web_search_options", Refused("Searches cost extra at the provider.")),
    ("functions", Refused("Use 'tools'.")),
    ("function_call", Refused("Use 'tool_choice'.")),
];

const RESPONSES: Table = &[
    ("model", Model),
    ("input", Conversation),
    ("instructions", Instructions),
    ("max_output_tokens", Limit),
    ("tools", Tools),
    ("tool_choice", Pass),
    ("parallel_tool_calls", Pass),
    ("reasoning", ReasoningObject),
    ("text", TextOptions),
    ("include", Pass),
    ("stream", Stream),
    ("stream_options", Only(&["include_obfuscation"])),
    ("truncation", Pass),
    ("temperature", Pass),
    ("top_p", Pass),
    ("top_logprobs", Pass),
    ("prompt_cache_key", Pass),
    ("prompt_cache_options", CacheOptions),
    ("prompt_cache_retention", CacheRetention),
    ("metadata", Pass),
    ("store", MustBeFalse("Answers are not stored. Leave the field out or send false.")),
    ("service_tier", OneOf(&["auto", "default"], "Only the default service tier is offered.")),
    ("user", Pass),
    ("safety_identifier", Pass),
    ("client_metadata", Pass),
    ("personality", Pass),
    ("image", Loose),
    ("max_tool_calls", Pass),
    ("previous_response_id", Refused(STORED)),
    ("conversation", Refused(STORED)),
    ("prompt", Refused(STORED)),
    ("background", Refused("A request cannot go on after its connection has ended.")),
    ("context_management", Refused(SEVERAL_MODELS)),
];

const EMBEDDINGS: Table =
    &[("model", Model), ("input", Embed), ("dimensions", Pass), ("encoding_format", Pass), ("user", Pass)];

const fn table(endpoint: Endpoint) -> Table {
    match endpoint {
        Endpoint::Messages | Endpoint::CountTokens => MESSAGES,
        Endpoint::Chat => CHAT,
        Endpoint::Responses => RESPONSES,
        Endpoint::Embeddings => EMBEDDINGS,
    }
}

/// The rule for a key, or `None` when nobody here knows it.
///
/// A key that equals a known one only without regard to case is refused: some readers would take it for the same.
pub(super) fn rule(endpoint: Endpoint, key: &str, at: usize) -> Result<Option<(&'static str, Rule)>, Fault> {
    let table = table(endpoint);
    if let Some(known) = table.iter().find(|(name, _)| *name == key) {
        return Ok(Some(*known));
    }
    // Names of ours are at most 24 letters; one folded letter has at most three bytes.
    let folds = |name: &str| key.len() <= 3 * name.len() && fold(key).eq(name.chars());
    if table.iter().any(|(name, _)| folds(name)) { Err(Fault::doubled(at)) } else { Ok(None) }
}

/// Lower case, the long s and the Kelvin sign included.
fn fold(text: &str) -> impl Iterator<Item = char> + '_ {
    text.chars().flat_map(char::to_uppercase).flat_map(char::to_lowercase)
}
