use blance_common::Secret;
use blance_shapes::Endpoint;
use serde_json::json;

use super::{Facts, SetupError, Tool, shell};
use crate::places::System;

/// What the customer does by hand.
#[derive(Clone, Debug)]
pub struct Steps {
    pub tool: Tool,
    /// Sentences, one for each step.
    pub steps: Vec<String>,
    /// Lines to copy: for a shell, or for a file of the tool. They never hold the key; `YOUR_API_KEY` stands there.
    pub lines: Vec<String>,
    /// The key to paste, when a step asks for it. Print it only on the wish of the customer.
    pub key: Secret<String>,
}

const KEY: &str = "YOUR_API_KEY";

pub(super) fn steps(tool: Tool, facts: &Facts) -> Result<Steps, SetupError> {
    let (api, v1) = (&facts.api, format!("{}/v1", facts.api));
    let messages = || facts.picks.one(Endpoint::Messages, tool);
    let chat = || facts.picks.one(Endpoint::Chat, tool);
    let (steps, lines) = match tool {
        Tool::VsCode => {
            let model = messages()?;
            let entry = json!({
                "vendor": "customendpoint",
                "apiType": "messages",
                "models": [{
                    "id": model.id,
                    "name": model.name,
                    "url": format!("{v1}/messages"),
                    "toolCalling": model.features.iter().any(|f| f == "tools"),
                    "vision": model.input.iter().any(|i| i == "image"),
                    "maxInputTokens": model.context_tokens,
                    "maxOutputTokens": model.max_output_tokens,
                }],
            });
            let text = serde_json::to_string_pretty(&entry).unwrap_or_default();
            let steps = [
                "Run the command \"Chat: Manage Language Models\".",
                "Select \"Add Models\", then \"Custom Endpoint\".",
                "Enter a group name, a display name and the key. As the API type, choose \"messages\".",
                "VS Code opens chatLanguageModels.json. Add the model below to the entry it made, then save.",
            ];
            (steps.map(str::to_owned).to_vec(), text.lines().map(str::to_owned).collect())
        }
        Tool::Cline => {
            let steps = vec![
                "Open Cline's settings.".to_owned(),
                "API Provider: OpenAI Compatible".to_owned(),
                format!("Base URL: {v1}"),
                "API Key: the key".to_owned(),
                format!("Model: {}", chat()?.id),
            ];
            (steps, Vec::new())
        }
        Tool::Aider => (
            vec![
                format!(
                    "Aider sends a temperature, and most models of today take none. Add this line to the file \
                     .aider.model.settings.yml in your home folder: {}",
                    no_temperature(&chat()?.id)
                ),
                "Set these variables, then start Aider with this model.".to_owned(),
            ],
            vec![
                export("OPENAI_API_BASE", &v1),
                export("OPENAI_API_KEY", KEY),
                format!("aider --model {}", word(&format!("openai/{}", chat()?.id))),
            ],
        ),
        Tool::Llm => (
            vec!["Store the key under the name blance. Then add the endpoint with a model.".to_owned()],
            vec![
                // It asks for the key, so the key does not get into the shell's history.
                "llm keys set blance".to_owned(),
                format!("llm openai endpoint add {} -m {} --key blance", word(&v1), word(&chat()?.id)),
            ],
        ),
        Tool::OpenAiSdk => (
            vec!["Set these variables. The base URL ends with /v1.".to_owned()],
            vec![export("OPENAI_BASE_URL", &v1), export("OPENAI_API_KEY", KEY)],
        ),
        Tool::AnthropicSdk => (
            vec!["Set these variables. The base URL has no /v1.".to_owned()],
            vec![export("ANTHROPIC_BASE_URL", api), export("ANTHROPIC_API_KEY", KEY)],
        ),
        Tool::ClaudeCode | Tool::Codex | Tool::OpenCode | Tool::Zed | Tool::Continue => {
            return Err(SetupError::NotSetUp(tool.name()));
        }
    };
    Ok(Steps { tool, steps, lines, key: facts.key.clone() })
}

/// What is still missing after the settings of a tool were written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Missing {
    pub says: String,
    /// A line for the shell.
    pub line: String,
}

/// Tools that do not take the key from their settings. `service` is our name in them.
pub fn missing(tool: Tool, service: &str) -> Option<Missing> {
    let id = tool.id();
    match tool {
        // Not for the whole shell: there it would also pay for our own program, which then could not show costs.
        Tool::OpenCode => Some(Missing {
            says: "OpenCode has to be version 2 or newer; an older one passes over these settings. It still needs the \
                   key and reads BLANCE_API_KEY when it starts, so start it like this:"
                .to_owned(),
            line: if cfg!(windows) {
                format!("$env:BLANCE_API_KEY = (blance token {id}); opencode")
            } else {
                format!("BLANCE_API_KEY=\"$(blance token {id})\" opencode")
            },
        }),
        Tool::Zed => Some(Missing {
            says: format!(
                "Zed still needs the key. In Zed, run \"agent: open settings\", open {service} under \"LLM Providers\" and \
                 paste the key there. This prints it:"
            ),
            line: format!("blance token {id}"),
        }),
        _ => None,
    }
}

/// A line of Aider's own list of models. Without it every request has `temperature: 0`.
pub(super) fn no_temperature(model: &str) -> String {
    // JSON is YAML too, so no name of a model can be more than a name.
    format!("- {}", json!({"name": format!("openai/{model}"), "use_temperature": false}))
}

/// One value in a line for the shell. Names of models come from the server.
fn word(text: &str) -> String {
    shell::word(text, System::this())
}

fn export(name: &str, value: &str) -> String {
    let value = if shell::is_plain(value) { format!("\"{value}\"") } else { word(value) };
    if cfg!(windows) { format!("$env:{name} = {value}") } else { format!("export {name}={value}") }
}
