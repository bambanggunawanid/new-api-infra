//! The model list. One body for both SDK families: each reads its own fields and passes over the others.

use blance_common::Ms;
use serde_json::{Value, json};

/// A model as customers see it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    /// The name customers send in `model`.
    pub id: String,
    /// The name for people.
    pub display_name: String,
    /// The family that made it, such as `anthropic`.
    pub owned_by: String,
    /// When it came out.
    pub created_at: Ms,
    /// The longest input it takes.
    pub context_tokens: u64,
    /// The longest answer it writes.
    pub max_output: u64,
}

impl Card {
    fn json(&self) -> Value {
        json!({
            "id": self.id,
            "object": "model",
            "type": "model",
            "created": self.created_at.get().div_euclid(1000),
            "created_at": self.created_at.rfc3339(),
            "owned_by": self.owned_by,
            "display_name": self.display_name,
            "max_input_tokens": self.context_tokens,
            "max_tokens": self.max_output,
            "capabilities": null,
            "lifecycle": "active",
        })
    }
}

/// The body of `GET /v1/models`: everything on one page.
pub fn list_body(models: &[Card]) -> String {
    json!({
        "object": "list",
        "data": models.iter().map(Card::json).collect::<Vec<_>>(),
        "has_more": false,
        "first_id": models.first().map(|m| &m.id),
        "last_id": models.last().map(|m| &m.id),
    })
    .to_string()
}

/// The body of `GET /v1/models/{id}`.
pub fn one_body(model: &Card) -> String {
    model.json().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(id: &str) -> Card {
        Card {
            id: id.into(),
            display_name: "Claude Sonnet 5.6".into(),
            owned_by: "anthropic".into(),
            created_at: Ms::parse("2026-12-21T00:00:00Z").unwrap(),
            context_tokens: 1_000_000,
            max_output: 128_000,
        }
    }

    #[test]
    fn both_families_find_their_fields() {
        let body: Value = serde_json::from_str(&list_body(&[card("a"), card("b")])).unwrap();
        assert_eq!((&body["object"], &body["has_more"]), (&json!("list"), &json!(false)));
        assert_eq!((&body["first_id"], &body["last_id"]), (&json!("a"), &json!("b")));
        let one: Value = serde_json::from_str(&one_body(&card("a"))).unwrap();
        assert_eq!(body["data"][0], one);
        // OpenAI: id, object, created in seconds, owned_by.
        assert_eq!((&one["object"], &one["created"]), (&json!("model"), &json!(1_797_811_200)));
        assert_eq!(one["owned_by"], "anthropic");
        // Anthropic: id, type, display_name, created_at as a date.
        assert_eq!((&one["type"], &one["display_name"]), (&json!("model"), &json!("Claude Sonnet 5.6")));
        assert_eq!(one["created_at"], "2026-12-21T00:00:00.000Z");
        assert_eq!((&one["max_input_tokens"], &one["max_tokens"]), (&json!(1_000_000), &json!(128_000)));
    }

    #[test]
    fn an_empty_list_is_a_list() {
        let body: Value = serde_json::from_str(&list_body(&[])).unwrap();
        assert_eq!(body, json!({"object":"list","data":[],"has_more":false,"first_id":null,"last_id":null}));
    }
}
