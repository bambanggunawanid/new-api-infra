//! What the real services refuse.

use std::fmt;

use http::Method;
use serde::de::{Deserializer as _, MapAccess, Visitor};
use serde_json::{Map, Value};

use super::fields;
use super::{ApiError, Endpoint, Flavour};
use crate::net::Call;

const VERSION_OLD: &str = "2023-06-01";
const VERSION_NEW: &str = "2026-10-21";

/// The method, content type and body of a request to `endpoint`.
pub(super) fn body(endpoint: &Endpoint, flavour: Flavour, call: &Call) -> Result<Value, ApiError> {
    let wanted = match endpoint {
        Endpoint::Hello => return allow(call, &[Method::HEAD, Method::GET]),
        Endpoint::Models => return allow(call, &[Method::GET]),
        _ => Method::POST,
    };
    allow(call, &[wanted])?;
    if !call.header("content-type").unwrap_or_default().starts_with("application/json") {
        return Err(ApiError::invalid("The content-type header must be application/json."));
    }
    // The gateway unpacks bodies itself, so a packed one here is a mistake.
    if call.header("content-encoding").is_some() {
        return Err(ApiError::invalid("A content-encoding header arrived although the body must be unpacked."));
    }
    if call.header("content-length").is_none() {
        return Err(ApiError::new(411, "invalid_request_error", "The content-length header is missing."));
    }
    let object = object(call)?;
    let anthropic = matches!(endpoint, Endpoint::Messages | Endpoint::CountTokens);
    if anthropic {
        messages(endpoint, call, &object)?;
    } else {
        openai(endpoint, flavour, &object)?;
    }
    Ok(Value::Object(object))
}

fn allow(call: &Call, methods: &[Method]) -> Result<Value, ApiError> {
    if methods.contains(&call.method) {
        Ok(Value::Null)
    } else {
        Err(ApiError::new(405, "invalid_request_error", "Method Not Allowed"))
    }
}

/// Reads the top level of the body. A doubled key is refused: the real services take one of the two, and nobody can
/// say which, so the gateway must never make one.
fn object(call: &Call) -> Result<Map<String, Value>, ApiError> {
    struct Top;
    impl<'de> Visitor<'de> for Top {
        type Value = Map<String, Value>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a JSON object")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut input: A) -> Result<Self::Value, A::Error> {
            let mut out = Map::new();
            while let Some((key, value)) = input.next_entry::<String, Value>()? {
                if out.insert(key.clone(), value).is_some() {
                    return Err(serde::de::Error::custom(format!("the key {key} stands there twice")));
                }
            }
            Ok(out)
        }
    }
    let mut reader = serde_json::Deserializer::from_slice(&call.body);
    reader
        .deserialize_map(Top)
        .and_then(|object| reader.end().map(|()| object))
        .map_err(|error| ApiError::invalid(&format!("The request body is not valid JSON: {error}")))
}

fn messages(endpoint: &Endpoint, call: &Call, body: &Map<String, Value>) -> Result<(), ApiError> {
    let version = call.header("anthropic-version");
    match version.as_deref() {
        None => return Err(ApiError::invalid("anthropic-version: header is required")),
        Some(VERSION_OLD | VERSION_NEW) => {}
        Some(other) => {
            return Err(ApiError::invalid(&format!("anthropic-version: \"{other}\" is not a valid version")));
        }
    }
    let beta = call.header("anthropic-beta").is_some_and(|all| !all.trim().is_empty());
    for name in body.keys().map(String::as_str) {
        let known = if *endpoint == Endpoint::CountTokens {
            fields::COUNT_TOKENS.contains(&name)
        } else {
            fields::MESSAGES.contains(&name)
                || (beta && fields::MESSAGES_BETA.contains(&name))
                || (version.as_deref() == Some(VERSION_OLD) && fields::SAMPLING.contains(&name))
        };
        if !known {
            return Err(ApiError::invalid(&format!("{name}: Extra inputs are not permitted")));
        }
    }
    text(body, "model", "model: Field required", "model: Input should be a valid string")?;
    let list = body.get("messages").ok_or_else(|| ApiError::invalid("messages: Field required"))?;
    let list = list.as_array().ok_or_else(|| ApiError::invalid("messages: Input should be a valid list"))?;
    if list.is_empty() {
        return Err(ApiError::invalid("messages: at least one message is required"));
    }
    for (at, message) in list.iter().enumerate() {
        if !matches!(message["role"].as_str(), Some("user" | "assistant" | "system")) {
            let text = format!("messages.{at}.role: Input should be 'user', 'assistant' or 'system'");
            return Err(ApiError::invalid(&text));
        }
        if !(message["content"].is_string() || message["content"].is_array()) {
            return Err(ApiError::invalid(&format!("messages.{at}.content: Field required")));
        }
    }
    ordinary_tools(body.get("tools"), list)?;
    if *endpoint == Endpoint::CountTokens {
        return countable(list);
    }
    let limit = body.get("max_tokens").ok_or_else(|| ApiError::invalid("max_tokens: Field required"))?;
    if !limit.is_u64() {
        return Err(ApiError::invalid("max_tokens: Input should be a valid integer greater than or equal to 0"));
    }
    if limit == 0 && body.get("stream") == Some(&Value::Bool(true)) {
        return Err(ApiError::invalid("max_tokens: 0 cannot be used with stream"));
    }
    if body.get("stream").is_some_and(|stream| !stream.is_boolean()) {
        return Err(ApiError::invalid("stream: Input should be a valid boolean"));
    }
    if let Some(metadata) = body.get("metadata").filter(|m| !m.is_null()) {
        let fields = metadata.as_object().ok_or_else(|| ApiError::invalid("metadata: Input should be an object"))?;
        for (name, value) in fields {
            if name != "user_id" {
                return Err(ApiError::invalid(&format!("metadata.{name}: Extra inputs are not permitted")));
            }
            if value.as_str().is_some_and(|id| id.chars().count() > 512) {
                return Err(ApiError::invalid("metadata.user_id: String should have at most 512 characters"));
            }
        }
    }
    Ok(())
}

/// Tools that the provider would run itself, in `tools` or added later by a `tool_addition` block. The real service runs and
/// bills them; here they are a mistake of the gateway, which must have refused them.
fn ordinary_tools(tools: Option<&Value>, messages: &[Value]) -> Result<(), ApiError> {
    const SERVER: [&str; 6] =
        ["web_search_", "web_fetch_", "code_execution_", "tool_search_tool_", "advisor_", "mcp_toolset"];
    let refuse = |path: String, tool: &Value| match tool["type"].as_str() {
        Some(kind) if SERVER.iter().any(|name| kind.starts_with(name)) => Err(ApiError::invalid(&format!(
            "{path}: Input tag '{kind}' is a server tool that the gateway must not send"
        ))),
        _ => Ok(()),
    };
    for (at, tool) in tools.and_then(Value::as_array).into_iter().flatten().enumerate() {
        refuse(format!("tools.{at}"), tool)?;
    }
    for (at, message) in messages.iter().enumerate() {
        for (nth, block) in message["content"].as_array().into_iter().flatten().enumerate() {
            if block["type"] == "tool_addition" {
                refuse(format!("messages.{at}.content.{nth}.tool.definition"), &block["tool"]["definition"])?;
            }
        }
    }
    Ok(())
}

/// The counter takes no picture or document that is only named.
fn countable(messages: &[Value]) -> Result<(), ApiError> {
    for (at, message) in messages.iter().enumerate() {
        for (nth, block) in message["content"].as_array().into_iter().flatten().enumerate() {
            if matches!(block["type"].as_str(), Some("image" | "document"))
                && let Some(kind @ ("url" | "file")) = block["source"]["type"].as_str()
            {
                let text = format!("messages.{at}.content.{nth}.source: `{kind}` sources are not supported here");
                return Err(ApiError::invalid(&text));
            }
        }
    }
    Ok(())
}

fn text(body: &Map<String, Value>, field: &str, missing: &str, wrong: &str) -> Result<(), ApiError> {
    match body.get(field) {
        None => Err(ApiError::invalid(missing).param(field).code("missing_required_parameter")),
        Some(Value::String(text)) if !text.is_empty() => Ok(()),
        Some(_) => Err(ApiError::invalid(wrong).param(field).code("invalid_type")),
    }
}

fn unknown(name: &str) -> ApiError {
    ApiError::invalid(&format!("Unknown parameter: '{name}'.")).param(name).code("unknown_parameter")
}

fn unsupported(name: &str, advice: &str) -> ApiError {
    let text = format!("Unsupported parameter: '{name}' is not supported with this model.{advice}");
    ApiError::invalid(&text).param(name).code("unsupported_parameter")
}

fn wrong_type(name: &str, wanted: &str) -> ApiError {
    let text = format!("Invalid type for '{name}': expected {wanted}.");
    ApiError::invalid(&text).param(name).code("invalid_type")
}

fn openai(endpoint: &Endpoint, flavour: Flavour, body: &Map<String, Value>) -> Result<(), ApiError> {
    let known = match endpoint {
        Endpoint::Chat => fields::CHAT,
        Endpoint::Responses => fields::RESPONSES,
        Endpoint::CountInput => fields::COUNT_INPUT,
        _ => fields::EMBEDDINGS,
    };
    for name in body.keys().map(String::as_str) {
        let only_openai = flavour == Flavour::OtherMaker && fields::CHAT_OPENAI_ONLY.contains(&name);
        if !known.contains(&name) || (*endpoint == Endpoint::Chat && only_openai) {
            return Err(unknown(name));
        }
    }
    let missing = "you must provide a model parameter";
    text(body, "model", missing, "Invalid type for 'model': expected a string.")?;
    let streaming = match body.get("stream") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(stream)) => *stream,
        Some(_) => return Err(wrong_type("stream", "a boolean")),
    };
    stream_options(endpoint, flavour, streaming, body.get("stream_options"))?;
    for name in ["max_tokens", "max_completion_tokens", "max_output_tokens"] {
        if body.get(name).is_some_and(|limit| !limit.is_null() && !limit.is_u64()) {
            return Err(wrong_type(name, "an integer"));
        }
    }
    match endpoint {
        Endpoint::Chat => chat(flavour, body),
        Endpoint::Embeddings => embeddings(body),
        _ => responses(body),
    }
}

fn stream_options(
    endpoint: &Endpoint,
    flavour: Flavour,
    streaming: bool,
    options: Option<&Value>,
) -> Result<(), ApiError> {
    let Some(options) = options.filter(|options| !options.is_null()) else { return Ok(()) };
    if !streaming {
        let text = "The 'stream_options' parameter is only allowed when 'stream' is enabled.";
        return Err(ApiError::invalid(text).param("stream_options"));
    }
    let known: &[&str] = match (endpoint, flavour) {
        (Endpoint::Chat, Flavour::OpenAi) => &["include_usage", "include_obfuscation"],
        (Endpoint::Chat, Flavour::OtherMaker) => &["include_usage"],
        _ => &["include_obfuscation"],
    };
    let fields = options.as_object().ok_or_else(|| wrong_type("stream_options", "an object"))?;
    match fields.keys().find(|name| !known.contains(&name.as_str())) {
        Some(name) => Err(unknown(&format!("stream_options.{name}"))),
        None => Ok(()),
    }
}

fn chat(flavour: Flavour, body: &Map<String, Value>) -> Result<(), ApiError> {
    if flavour == Flavour::OpenAi {
        if body.get("max_tokens").is_some_and(|limit| !limit.is_null()) {
            return Err(unsupported("max_tokens", " Use 'max_completion_tokens' instead."));
        }
        // Current models refuse it even when it is 1.
        if body.contains_key("n") {
            return Err(unsupported("n", ""));
        }
    }
    let messages = body.get("messages").ok_or_else(|| {
        ApiError::invalid("Missing required parameter: 'messages'.")
            .param("messages")
            .code("missing_required_parameter")
    })?;
    let messages = messages.as_array().ok_or_else(|| wrong_type("messages", "an array of objects"))?;
    if messages.is_empty() {
        return Err(ApiError::invalid("Invalid 'messages': empty array.").param("messages").code("empty_array"));
    }
    for (at, message) in messages.iter().enumerate() {
        if !matches!(
            message["role"].as_str(),
            Some("system" | "developer" | "user" | "assistant" | "tool" | "function")
        ) {
            let param = format!("messages[{at}].role");
            return Err(ApiError::invalid(&format!("Invalid value for '{param}'."))
                .param(&param)
                .code("invalid_value"));
        }
    }
    Ok(())
}

fn embeddings(body: &Map<String, Value>) -> Result<(), ApiError> {
    let bad = |text: &str| ApiError::invalid(text).param("input");
    match body.get("input") {
        None => Err(bad("Missing required parameter: 'input'.").code("missing_required_parameter")),
        Some(Value::String(text)) if !text.is_empty() => Ok(()),
        Some(Value::Array(items)) if !items.is_empty() && items.len() <= 2_048 => Ok(()),
        Some(_) => Err(bad("'$.input' is invalid.")),
    }?;
    match body.get("encoding_format").and_then(Value::as_str) {
        Some("float" | "base64") | None => Ok(()),
        Some(_) => Err(ApiError::invalid("Invalid value for 'encoding_format'.").param("encoding_format")),
    }
}

fn responses(body: &Map<String, Value>) -> Result<(), ApiError> {
    if !matches!(body.get("input"), Some(Value::String(_) | Value::Array(_))) {
        let text = "Missing required parameter: 'input'.";
        return Err(ApiError::invalid(text).param("input").code("missing_required_parameter"));
    }
    if body.get("max_output_tokens").and_then(Value::as_u64).is_some_and(|limit| limit < 16) {
        let text = "Invalid 'max_output_tokens': integer below minimum value. Expected a value >= 16.";
        return Err(ApiError::invalid(text).param("max_output_tokens").code("integer_below_min_value"));
    }
    for (at, item) in body.get("input").and_then(Value::as_array).into_iter().flatten().enumerate() {
        // Only an id: a stored item, which may belong to another customer of the same account.
        if item.get("id").is_some() && item.get("type").is_none() && item.get("role").is_none() {
            let text = format!(
                "Item with id '{}' not found. Items are not persisted when `store` is set to false.",
                item["id"].as_str().unwrap_or_default()
            );
            return Err(ApiError::invalid(&text).param(&format!("input[{at}]")));
        }
    }
    for (at, tool) in body.get("tools").and_then(Value::as_array).into_iter().flatten().enumerate() {
        if !tool["type"].is_string() {
            let param = format!("tools[{at}].type");
            let text = format!("Missing required parameter: '{param}'.");
            return Err(ApiError::invalid(&text).param(&param).code("missing_required_parameter"));
        }
    }
    Ok(())
}
