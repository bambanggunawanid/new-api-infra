use blance_money::Usage;
use serde_json::{Value, json};

/// `usage` as Chat Completions reports it.
pub fn chat_usage(usage: &Usage) -> Value {
    json!({
        "prompt_tokens": usage.total_input(),
        "completion_tokens": usage.output,
        "total_tokens": usage.total_input().saturating_add(usage.output),
        "prompt_tokens_details": {
            "cached_tokens": usage.read,
            "cache_write_tokens": usage.write_5m.saturating_add(usage.write_1h),
            "audio_tokens": 0,
        },
        "completion_tokens_details": {
            "reasoning_tokens": usage.thinking,
            "audio_tokens": 0,
            "accepted_prediction_tokens": 0,
            "rejected_prediction_tokens": 0,
        },
    })
}

/// `usage` as the Messages format reports it.
pub fn messages_usage(usage: &Usage) -> Value {
    json!({
        "input_tokens": usage.input,
        "cache_creation_input_tokens": usage.write_5m.saturating_add(usage.write_1h),
        "cache_read_input_tokens": usage.read,
        "cache_creation": {
            "ephemeral_5m_input_tokens": usage.write_5m,
            "ephemeral_1h_input_tokens": usage.write_1h,
        },
        "output_tokens": usage.output,
        "output_tokens_details": {"thinking_tokens": usage.thinking},
    })
}

/// `usage` as Responses reports it.
pub fn responses_usage(usage: &Usage) -> Value {
    json!({
        "input_tokens": usage.total_input(),
        "input_tokens_details": {
            "cached_tokens": usage.read,
            "cache_write_tokens": usage.write_5m.saturating_add(usage.write_1h),
            "cache_write_tokens_details": {"ttl_30m_tokens": usage.write_5m, "ttl_12h_tokens": usage.write_1h},
        },
        "output_tokens": usage.output,
        "output_tokens_details": {"reasoning_tokens": usage.thinking},
        "total_tokens": usage.total_input().saturating_add(usage.output),
    })
}
