//! The first request in four forms (PAR-103). Only the two marked lines differ from the code people have already.

use blance_shapes::{Endpoint, ModelCard};
use serde::Serialize;

/// A line of code. The marked ones are the change.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub(super) struct Line {
    text: String,
    new: bool,
}

/// A language or library with its name on the tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub(super) struct Language {
    pub id: &'static str,
    pub name: &'static str,
}

const PYTHON: Language = Language { id: "python", name: "Python" };
const NODE: Language = Language { id: "node", name: "Node.js" };
const CURL: Language = Language { id: "curl", name: "curl" };
const ANTHROPIC: Language = Language { id: "anthropic", name: "Anthropic SDK" };

/// The longest answer in the examples.
pub(super) const LIMIT: u64 = 200;

/// The ways to ask this model.
pub(super) fn languages(model: &ModelCard) -> Vec<Language> {
    let has = |endpoint| model.endpoints.contains(&endpoint);
    let mut out = Vec::new();
    if has(Endpoint::Chat) || has(Endpoint::Embeddings) {
        out.extend([PYTHON, NODE, CURL]);
    }
    if has(Endpoint::Messages) {
        out.push(ANTHROPIC);
    }
    out
}

/// What the example is about.
pub(super) struct Example<'a> {
    /// `https://api.example.com`
    pub api: &'a str,
    pub key: &'a str,
    pub model: &'a str,
    /// It turns text into numbers and answers nothing.
    pub embeds: bool,
}

impl Example<'_> {
    /// The code. A line that begins with `+` is marked.
    pub fn code(&self, language: Language) -> Vec<Line> {
        let Self { api, key, model, embeds } = self;
        let text = match (language.id, embeds) {
            ("node", false) => format!(
                r#"import OpenAI from "openai";

const client = new OpenAI({{
+  baseURL: "{api}/v1",
+  apiKey: "{key}",
}});

const answer = await client.chat.completions.create({{
  model: "{model}",
  max_tokens: {LIMIT},
  messages: [{{ role: "user", content: "Say hello" }}],
}});
console.log(answer.choices[0].message.content);"#
            ),
            ("node", true) => format!(
                r#"import OpenAI from "openai";

const client = new OpenAI({{
+  baseURL: "{api}/v1",
+  apiKey: "{key}",
}});

const answer = await client.embeddings.create({{
  model: "{model}",
  input: "Say hello",
}});
console.log(answer.data[0].embedding.length);"#
            ),
            ("curl", false) => format!(
                r#"+curl {api}/v1/chat/completions \
+  -H "Authorization: Bearer {key}" \
  -H "Content-Type: application/json" \
  -d '{{
    "model": "{model}",
    "max_tokens": {LIMIT},
    "messages": [{{"role": "user", "content": "Say hello"}}]
  }}'"#
            ),
            ("curl", true) => format!(
                r#"+curl {api}/v1/embeddings \
+  -H "Authorization: Bearer {key}" \
  -H "Content-Type: application/json" \
  -d '{{
    "model": "{model}",
    "input": "Say hello"
  }}'"#
            ),
            ("anthropic", _) => format!(
                r#"from anthropic import Anthropic

client = Anthropic(
+    base_url="{api}",
+    api_key="{key}",
)

answer = client.messages.create(
    model="{model}",
    max_tokens={LIMIT},
    messages=[{{"role": "user", "content": "Say hello"}}],
)
print(answer.content[0].text)"#
            ),
            (_, true) => format!(
                r#"from openai import OpenAI

client = OpenAI(
+    base_url="{api}/v1",
+    api_key="{key}",
)

answer = client.embeddings.create(
    model="{model}",
    input="Say hello",
)
print(len(answer.data[0].embedding))"#
            ),
            _ => format!(
                r#"from openai import OpenAI

client = OpenAI(
+    base_url="{api}/v1",
+    api_key="{key}",
)

answer = client.chat.completions.create(
    model="{model}",
    max_tokens={LIMIT},
    messages=[{{"role": "user", "content": "Say hello"}}],
)
print(answer.choices[0].message.content)"#
            ),
        };
        lines(&text)
    }

    /// The variables that SDKs and tools read.
    pub fn variables(&self) -> Vec<Line> {
        let Self { api, key, .. } = self;
        lines(&format!(
            "OPENAI_BASE_URL={api}/v1\nOPENAI_API_KEY={key}\nANTHROPIC_BASE_URL={api}\nANTHROPIC_API_KEY={key}"
        ))
    }
}

fn lines(text: &str) -> Vec<Line> {
    let line = |line: &str| {
        let marked = line.strip_prefix('+');
        Line { text: marked.unwrap_or(line).to_owned(), new: marked.is_some() }
    };
    text.lines().map(line).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_has_examples_only_for_what_it_answers() {
        let model = |endpoints: &[&str]| -> ModelCard {
            let price = serde_json::json!({});
            serde_json::from_value(serde_json::json!({
                "id": "m-1", "name": "M", "maker": "Maker", "description": "", "context_tokens": 1, "max_output_tokens": 1,
                "input": [], "features": [], "endpoints": endpoints, "price": price, "retires_at": null, "available": true,
            }))
            .unwrap()
        };
        assert_eq!(languages(&model(&["chat"])), [PYTHON, NODE, CURL]);
        assert_eq!(languages(&model(&["messages", "chat"])).last(), Some(&ANTHROPIC));
        assert_eq!(languages(&model(&["embeddings"])).len(), 3);
        assert!(languages(&model(&["responses"])).is_empty());
    }

    #[test]
    fn every_example_marks_the_address_and_the_key_and_nothing_else() {
        for embeds in [false, true] {
            let example = Example { api: "https://api.example.com", key: "sk-1", model: "m-1", embeds };
            for language in [PYTHON, NODE, CURL, ANTHROPIC] {
                let code = example.code(language);
                let marked: Vec<&str> = code.iter().filter(|line| line.new).map(|line| line.text.as_str()).collect();
                assert_eq!(marked.len(), 2, "{language:?}");
                assert!(marked[0].contains("https://api.example.com") && marked[1].contains("sk-1"), "{language:?}");
                assert!(
                    code.iter().any(|line| line.text.contains("m-1")) && !code.iter().any(|l| l.text.contains("{{"))
                );
            }
            // The path stands in the address for OpenAI's SDK, not for Anthropic's.
            assert!(example.code(ANTHROPIC)[3].text.ends_with("example.com\","));
            assert!(example.code(PYTHON)[3].text.ends_with("/v1\","));
        }
    }
}
