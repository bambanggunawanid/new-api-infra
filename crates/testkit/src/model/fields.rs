//! The official parameter lists, read on 23 December 2026 from the providers' references.

/// `POST /v1/messages`.
pub(super) const MESSAGES: &[&str] = &[
    "max_tokens", "messages", "model", "cache_control", "container", "diagnostics", "inference_geo", "metadata",
    "output_config", "service_tier", "speed", "stop_sequences", "stream", "system", "thinking", "tool_choice", "tools",
];

/// Fields of `/v1/messages` that need a value in `anthropic-beta`. `safeguards` is sent by Claude Code in auto mode.
pub(super) const MESSAGES_BETA: &[&str] = &[
    "billing_policy", "compaction", "context_management", "fallback_credit_token", "fallbacks", "mcp_servers",
    "output_format", "resumption", "safeguards", "server_timeout_minutes", "thread",
];

/// Removed with API version 2026-10-21, still there in 2023-06-01.
pub(super) const SAMPLING: &[&str] = &["temperature", "top_p", "top_k"];

/// `POST /v1/messages/count_tokens`. No `metadata`, `max_tokens` or `stream`.
pub(super) const COUNT_TOKENS: &[&str] = &[
    "messages", "model", "cache_control", "output_config", "speed", "system", "thinking", "tool_choice", "tools",
];

/// `POST /v1/chat/completions` at OpenAI.
pub(super) const CHAT: &[&str] = &[
    "messages", "model", "audio", "frequency_penalty", "function_call", "functions", "logit_bias", "logprobs",
    "max_completion_tokens", "max_tokens", "metadata", "modalities", "moderation", "n", "parallel_tool_calls",
    "prediction", "presence_penalty", "prompt_cache_key", "prompt_cache_options", "prompt_cache_retention",
    "reasoning_effort", "response_format", "safety_identifier", "seed", "service_tier", "stop", "store", "stream",
    "stream_options", "temperature", "tool_choice", "tools", "top_logprobs", "top_p", "user", "verbosity",
    "web_search_options",
];

/// Fields of the list above that exist only at OpenAI. Other makers of the same format refuse them.
pub(super) const CHAT_OPENAI_ONLY: &[&str] = &[
    "audio", "function_call", "functions", "max_completion_tokens", "metadata", "modalities", "moderation",
    "prediction", "prompt_cache_key", "prompt_cache_options", "prompt_cache_retention", "safety_identifier",
    "service_tier", "store", "verbosity", "web_search_options",
];

/// `POST /v1/responses`. `client_metadata` and `personality` are what Codex sends.
pub(super) const RESPONSES: &[&str] = &[
    "access_programs", "background", "background_options", "client_metadata", "context_management", "conversation",
    "image", "include", "input", "instructions", "max_output_tokens", "max_tool_calls", "metadata", "model",
    "moderation", "parallel_tool_calls", "personality", "previous_response_id", "prompt", "prompt_cache_key",
    "prompt_cache_options", "prompt_cache_retention", "reasoning", "safety_identifier", "service_tier",
    "storage_routing", "store", "stream", "stream_options", "temperature", "text", "tool_choice", "tools",
    "top_logprobs", "top_p", "truncation", "user",
];

/// `POST /v1/responses/input_tokens`.
pub(super) const COUNT_INPUT: &[&str] = &[
    "access_programs", "conversation", "input", "instructions", "model", "parallel_tool_calls", "personality",
    "previous_response_id", "reasoning", "text", "tool_choice", "tools", "truncation",
];

/// `POST /v1/embeddings`. No `store`, `service_tier` or `safety_identifier`.
pub(super) const EMBEDDINGS: &[&str] = &["input", "model", "dimensions", "encoding_format", "user"];
