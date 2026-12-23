//! Embeddings and the list of models.

use data_encoding::BASE64;
use serde_json::{Value, json};

use super::answer::Message;
use super::{ApiError, Ask, CREATED};

/// Length of a vector when the request does not name one. The real ones are longer; short ones are easier to read.
const DIMENSIONS: usize = 8;

/// Vectors for every input, in the encoding that was asked for.
pub(super) fn embeddings(message: &Message, ask: &Ask) -> Value {
    let inputs = match &ask.body["input"] {
        // A list of token ids is one input.
        Value::Array(items) if !items.iter().all(Value::is_number) => items.len(),
        _ => 1,
    };
    let length =
        ask.body["dimensions"].as_u64().and_then(|n| usize::try_from(n).ok()).unwrap_or(DIMENSIONS).clamp(1, 4_096);
    let vectors: Vec<Value> = (0..inputs)
        .map(|at| {
            let numbers = (0..length).map(|place| if place == at % length { 1.0_f32 } else { 0.0 });
            let embedding = if ask.body["encoding_format"] == "base64" {
                BASE64.encode(&numbers.flat_map(f32::to_le_bytes).collect::<Vec<u8>>()).into()
            } else {
                numbers.collect::<Value>()
            };
            json!({"object": "embedding", "index": at, "embedding": embedding})
        })
        .collect();
    let input = message.within(None).usage.total_input();
    json!({
        "object": "list", "data": vectors, "model": message.model.as_deref().unwrap_or(&ask.model),
        "usage": {"prompt_tokens": input, "total_tokens": input},
    })
}

fn one(id: &str, anthropic: bool) -> Value {
    if anthropic {
        json!({
            "type": "model", "id": id, "display_name": id, "created_at": "2026-12-01T00:00:00Z",
            "lifecycle": "active", "max_input_tokens": 1_000_000, "max_tokens": 128_000,
            "deprecated_at": null, "retires_at": null, "capabilities": {},
        })
    } else {
        json!({"id": id, "object": "model", "created": CREATED, "owned_by": "mock"})
    }
}

/// The list, or the one model that the path names.
pub(super) fn models(names: &[String], path: &str, anthropic: bool) -> Result<Value, ApiError> {
    if let Some(name) = path.strip_prefix("/v1/models/") {
        return if names.iter().any(|known| known == name) {
            Ok(one(name, anthropic))
        } else {
            Err(ApiError::model_not_found(name))
        };
    }
    let data: Vec<Value> = names.iter().map(|name| one(name, anthropic)).collect();
    Ok(if anthropic {
        json!({"data": data, "has_more": false, "first_id": names.first(), "last_id": names.last()})
    } else {
        json!({"object": "list", "data": data})
    })
}
