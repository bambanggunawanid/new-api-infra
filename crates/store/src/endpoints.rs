//! At which addresses a model can be used. The price lists and the model API both ask here, so that no list names an
//! address that answers 400 (20-relay.md 5.2).

use blance_shapes::Endpoint;

use crate::catalogue::Provider;
use crate::names::{ModelKind, Wire};

/// Presets with the OpenAI wire that have chat and nothing else. They are those of the relay's `presets/providers.toml`.
const CHAT_ONLY: &[&str] = &["openrouter", "deepseek", "moonshot", "groq", "fireworks", "together", "gemini", "xai"];

/// What a provider with the OpenAI wire has when its options name nothing.
fn usual(preset: &str) -> Vec<Endpoint> {
    match preset {
        "openai" => vec![Endpoint::Chat, Endpoint::Responses, Endpoint::Embeddings],
        preset if CHAT_ONLY.contains(&preset) => vec![Endpoint::Chat],
        _ => vec![Endpoint::Chat, Endpoint::Embeddings],
    }
}

impl Provider {
    /// The endpoints that this provider has in its own format: `options.endpoints`, or else what is usual for its preset.
    pub fn own_endpoints(&self) -> Vec<Endpoint> {
        if self.wire == Wire::Anthropic {
            return vec![Endpoint::Messages];
        }
        let named: Option<Vec<String>> =
            self.options.get("endpoints").and_then(|names| serde_json::from_value(names.clone()).ok());
        match named {
            Some(names) => {
                let has = |e: &Endpoint| *e != Endpoint::Messages && names.iter().any(|name| name == e.as_str());
                Endpoint::ALL.into_iter().filter(has).collect()
            }
            None => usual(&self.preset),
        }
    }

    /// The endpoints at which a model of this kind can be used here, the converted ones included: Chat Completions for
    /// Anthropic's format, and Messages for a provider that has Responses.
    pub fn endpoints(&self, kind: ModelKind) -> Vec<Endpoint> {
        let own = self.own_endpoints();
        let answers = |endpoint: &Endpoint| match (endpoint, kind) {
            (Endpoint::Embeddings, ModelKind::Embedding) => own.contains(&Endpoint::Embeddings),
            (Endpoint::Embeddings, _) | (_, ModelKind::Embedding) => false,
            (Endpoint::Chat, _) => self.wire == Wire::Anthropic || own.contains(&Endpoint::Chat),
            (Endpoint::Messages, _) => self.wire == Wire::Anthropic || own.contains(&Endpoint::Responses),
            (Endpoint::Responses, _) => own.contains(&Endpoint::Responses),
        };
        Endpoint::ALL.into_iter().filter(answers).collect()
    }
}

/// The endpoints of a model that several providers serve: each one that answers at some of them.
pub fn endpoints<'p>(kind: ModelKind, providers: impl IntoIterator<Item = &'p Provider>) -> Vec<Endpoint> {
    let some: Vec<Endpoint> = providers.into_iter().flat_map(|provider| provider.endpoints(kind)).collect();
    Endpoint::ALL.into_iter().filter(|endpoint| some.contains(endpoint)).collect()
}

#[cfg(test)]
mod tests {
    use blance_common::ProviderId;
    use serde_json::{Value, json};

    use super::*;
    use crate::catalogue::Countries;
    use crate::names::ProviderState;

    fn provider(wire: Wire, preset: &str, options: Value) -> Provider {
        Provider {
            id: ProviderId(1),
            name: String::new(),
            wire,
            preset: preset.to_owned(),
            base_url: String::new(),
            state: ProviderState::On,
            state_reason: None,
            approval_ref: None,
            countries: Countries::Everywhere,
            options,
            keys: Vec::new(),
        }
    }

    #[test]
    fn a_model_is_offered_only_where_its_provider_answers() {
        use Endpoint::{Chat, Embeddings, Messages, Responses};
        let chat = |wire, preset: &str, options| provider(wire, preset, options).endpoints(ModelKind::Chat);
        assert_eq!(chat(Wire::Anthropic, "anthropic", json!({})), [Messages, Chat]);
        assert_eq!(chat(Wire::OpenAi, "openai", json!({})), [Messages, Chat, Responses]);
        for preset in ["gemini", "deepseek", "groq", "mistral", "custom", ""] {
            assert_eq!(chat(Wire::OpenAi, preset, json!({})), [Chat], "{preset}");
        }
        assert_eq!(chat(Wire::OpenAi, "openai", json!({"endpoints": ["chat"]})), [Chat], "options win");
        assert_eq!(chat(Wire::OpenAi, "gemini", json!({"endpoints": ["responses"]})), [Messages, Responses]);
        assert_eq!(chat(Wire::OpenAi, "openai", json!({"endpoints": "chat"})).len(), 3, "a mistake is no option");
        let words = |preset: &str| provider(Wire::OpenAi, preset, json!({})).endpoints(ModelKind::Embedding);
        assert_eq!(
            (words("openai"), words("mistral"), words("custom")),
            (vec![Embeddings], vec![Embeddings], vec![Embeddings])
        );
        assert_eq!(words("gemini"), []);
        let both = [provider(Wire::OpenAi, "openai", json!({})), provider(Wire::Anthropic, "anthropic", json!({}))];
        assert_eq!(endpoints(ModelKind::Chat, &both), [Messages, Chat, Responses]);
    }
}
