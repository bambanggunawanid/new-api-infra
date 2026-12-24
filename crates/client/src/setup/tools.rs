//! What each tool gets. The names are those of the tools' own documentation, noted in `research/clients.md` 4.10.

use blance_shapes::{Endpoint, ModelCard};
use serde_json::{Map, Value, json};

use super::{Facts, SetupError, Tool};

/// Entries of a settings file.
pub(super) enum Change {
    Json(Vec<(Vec<String>, Value)>),
    /// Codex: values at the top, then tables.
    Toml(Vec<(Vec<String>, Value)>),
    /// Continue: one more item in the list `models`.
    Yaml(Vec<(&'static str, String)>),
}

/// The largest answer that a tool may ask for when the balance is small.
pub(super) const SMALL_ANSWER: u64 = 16_000;

pub(super) fn entries(tool: Tool, facts: &Facts) -> Result<Option<Change>, SetupError> {
    Ok(Some(match tool {
        Tool::ClaudeCode => Change::Json(claude_code(facts)?),
        Tool::Codex => Change::Toml(codex(facts)?),
        Tool::OpenCode => Change::Json(vec![(path(&["providers", "blance"]), open_code(facts))]),
        Tool::Zed => {
            Change::Json(vec![(path(&["language_models", "anthropic_compatible", &facts.service]), zed(facts)?)])
        }
        Tool::Continue => Change::Yaml(continue_model(facts)?),
        Tool::VsCode | Tool::Cline | Tool::Aider | Tool::Llm | Tool::OpenAiSdk | Tool::AnthropicSdk => return Ok(None),
    }))
}

fn path(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| (*n).to_owned()).collect()
}

/// `~/.claude/settings.json`. The key is not in it: the tool asks `blance token` for it.
pub(super) fn claude_code(facts: &Facts) -> Result<Vec<(Vec<String>, Value)>, SetupError> {
    let picks = &facts.picks;
    let mut out = vec![
        (path(&["apiKeyHelper"]), json!(facts.token_command(Tool::ClaudeCode)?)),
        // Without `/v1`: the tool adds it.
        (path(&["env", "ANTHROPIC_BASE_URL"]), json!(facts.api)),
        (path(&["env", "CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY"]), json!("1")),
    ];
    let mut any = false;
    for (family, name) in [
        ("opus", "ANTHROPIC_DEFAULT_OPUS_MODEL"),
        ("sonnet", "ANTHROPIC_DEFAULT_SONNET_MODEL"),
        ("haiku", "ANTHROPIC_DEFAULT_HAIKU_MODEL"),
    ] {
        if let Some(model) = picks.family(family) {
            any = true;
            out.push((path(&["env", name]), json!(model)));
        }
    }
    if let Some(wish) = &picks.wished {
        if !picks.with(Endpoint::Messages).any(|m| m.id == *wish) {
            return Err(SetupError::NoModel(Tool::ClaudeCode.name()));
        }
        out.push((path(&["model"]), json!(wish)));
    } else if !any {
        return Err(SetupError::NoModel(Tool::ClaudeCode.name()));
    }
    if facts.small_balance {
        out.push((path(&["env", "CLAUDE_CODE_MAX_OUTPUT_TOKENS"]), json!(SMALL_ANSWER.to_string())));
    }
    Ok(out)
}

/// `~/.codex/config.toml`. It speaks only the Responses format.
pub(super) fn codex(facts: &Facts) -> Result<Vec<(Vec<String>, Value)>, SetupError> {
    let model = facts.picks.for_codex()?;
    let provider = |name: &str| path(&["model_providers", "blance", name]);
    let auth = |name: &str| path(&["model_providers", "blance", "auth", name]);
    Ok(vec![
        (path(&["model"]), json!(model.id)),
        (path(&["model_provider"]), json!("blance")),
        // The search of the model's maker is not offered here.
        (path(&["web_search"]), json!("disabled")),
        (provider("name"), json!(facts.service)),
        (provider("base_url"), json!(format!("{}/v1", facts.api))),
        (provider("wire_api"), json!("responses")),
        (provider("requires_openai_auth"), json!(false)),
        // Not together with `env_key`.
        (auth("command"), json!(facts.program.display().to_string())),
        (auth("args"), json!(["token", Tool::Codex.id()])),
    ])
}

/// `opencode run` does not wait for the list from the server: it knows only the models that stand here.
fn open_code(facts: &Facts) -> Value {
    let models: Map<String, Value> =
        facts.picks.with(Endpoint::Chat).map(|model| (model.id.clone(), json!({}))).collect();
    json!({
        "name": facts.service,
        "package": "@opencode/ai/providers/openai-compatible",
        "settings": {"baseURL": format!("{}/v1", facts.api)},
        "env": ["BLANCE_API_KEY"],
        "discovery": {"format": "openai"},
        "models": models,
    })
}

fn zed(facts: &Facts) -> Result<Value, SetupError> {
    let model = |m: &ModelCard| {
        let most = if facts.small_balance { m.max_output_tokens.min(SMALL_ANSWER) } else { m.max_output_tokens };
        json!({
            "name": m.id,
            "display_name": m.name,
            "max_tokens": m.context_tokens,
            "max_output_tokens": most,
            "capabilities": {
                "tools": m.features.iter().any(|f| f == "tools"),
                "images": m.input.iter().any(|i| i == "image"),
            },
        })
    };
    let models: Vec<Value> = match &facts.picks.wished {
        Some(_) => vec![model(facts.picks.one(Endpoint::Messages, Tool::Zed)?)],
        None => facts.picks.with(Endpoint::Messages).map(model).collect(),
    };
    if models.is_empty() {
        return Err(SetupError::NoModel(Tool::Zed.name()));
    }
    Ok(json!({"api_url": facts.api, "available_models": models}))
}

/// The key stands in this file, because the tool has no other way.
fn continue_model(facts: &Facts) -> Result<Vec<(&'static str, String)>, SetupError> {
    let model = facts.picks.one(Endpoint::Chat, Tool::Continue)?;
    Ok(vec![
        ("name", model.name.clone()),
        ("provider", "openai".to_owned()),
        ("model", model.id.clone()),
        ("apiBase", format!("{}/v1", facts.api)),
        ("apiKey", facts.key.expose().clone()),
    ])
}
