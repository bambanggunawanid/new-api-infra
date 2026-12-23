use bytes::Bytes;
use serde_json::{Map, Value, json};

use crate::Error;
use crate::attach::Attachment;

/// 32 MiB is what the server takes. A little less, so that a proxy's framing does not decide.
const LARGEST_BODY: usize = 32 * 1024 * 1024 - 4096;
/// The longest answer when nobody chose one. Enough for any conversation, and what is held for it stays small.
const USUAL_LONGEST: u64 = 16_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
}

/// One turn of a conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    pub role: Role,
    pub text: String,
    /// Only for the user.
    pub files: Vec<Attachment>,
}

impl Turn {
    pub fn user(text: impl Into<String>) -> Self {
        Self { role: Role::User, text: text.into(), files: Vec::new() }
    }

    pub fn assistant(text: impl Into<String>) -> Self {
        Self { role: Role::Assistant, text: text.into(), files: Vec::new() }
    }

    #[must_use]
    pub fn with(mut self, files: Vec<Attachment>) -> Self {
        self.files = files;
        self
    }
}

/// Everything one model request says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub model: String,
    /// Empty: nothing is sent.
    pub system: String,
    /// The last one is the user's.
    pub turns: Vec<Turn>,
    /// The longest answer in tokens. See [`usual_longest`].
    pub longest: u64,
}

/// The longest answer to ask for when the customer chose none.
pub fn usual_longest(model_most: u64) -> u64 {
    model_most.clamp(1, USUAL_LONGEST)
}

impl Question {
    /// The body of `POST /v1/messages`.
    pub(crate) fn body(&self) -> Result<Bytes, Error> {
        let mut fields = self.shared()?;
        fields.insert("max_tokens".to_owned(), Value::from(self.longest.max(1)));
        fields.insert("stream".to_owned(), Value::Bool(true));
        finish(fields)
    }

    /// The body of `POST /v1/messages/count_tokens`.
    pub(crate) fn body_to_count(&self) -> Result<Bytes, Error> {
        finish(self.shared()?)
    }

    fn shared(&self) -> Result<Map<String, Value>, Error> {
        // Known before anything is copied: base64 makes four bytes out of three.
        let files: usize = self.turns.iter().flat_map(|t| &t.files).map(|f| f.bytes.len()).sum();
        if files / 3 * 4 > LARGEST_BODY {
            return Err(too_large());
        }
        if self.model.is_empty() || self.model.chars().count() > 100 {
            return Err(Error::Wrong("Choose a model.".to_owned()));
        }
        // An answer that was lost before its first word leaves an empty turn, which the format does not allow.
        let messages: Vec<Value> = self.turns.iter().filter(|t| !t.is_empty()).map(Turn::json).collect();
        if messages.last().is_none_or(|last| last["role"] != "user") {
            return Err(Error::Wrong("There is no question to send.".to_owned()));
        }
        let mut fields = Map::new();
        fields.insert("model".to_owned(), Value::from(self.model.as_str()));
        if !self.system.trim().is_empty() {
            fields.insert("system".to_owned(), Value::from(self.system.as_str()));
        }
        fields.insert("messages".to_owned(), Value::Array(messages));
        Ok(fields)
    }
}

fn finish(fields: Map<String, Value>) -> Result<Bytes, Error> {
    let body = Value::Object(fields).to_string();
    if body.len() > LARGEST_BODY { Err(too_large()) } else { Ok(body.into()) }
}

fn too_large() -> Error {
    Error::Wrong("The question with its files is larger than 32 MB. Send fewer or smaller files.".to_owned())
}

impl Turn {
    fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.files.is_empty()
    }

    fn json(&self) -> Value {
        let role = match self.role {
            Role::User => "user",
            Role::Assistant => "assistant",
        };
        if self.role == Role::Assistant || self.files.is_empty() {
            // White space at the end of an answer is refused by the model's maker.
            let text = if self.role == Role::Assistant { self.text.trim_end() } else { self.text.as_str() };
            return json!({"role": role, "content": text});
        }
        let mut blocks: Vec<Value> = self.files.iter().map(Attachment::block).collect();
        if !self.text.trim().is_empty() {
            blocks.push(json!({"type": "text", "text": self.text}));
        }
        json!({"role": role, "content": blocks})
    }
}

#[cfg(test)]
mod tests {
    use blance_wire::Endpoint;
    use blance_wire::scan::scan;

    use super::*;

    fn question(turns: Vec<Turn>) -> Question {
        Question { model: "m".into(), system: String::new(), turns, longest: 100 }
    }

    #[test]
    fn a_question_is_what_the_server_accepts() {
        let picture = Attachment::from_bytes("a.png", b"\x89PNG\r\n\x1a\nxxxx".to_vec()).unwrap();
        let notes = Attachment::from_bytes("notes.txt", b"satu\ndua".to_vec()).unwrap();
        let turns = vec![
            Turn::user("Halo"),
            Turn::assistant("Ya.  \n"),
            Turn::assistant(""),
            Turn::user("Apa ini?").with(vec![picture, notes]),
        ];
        let mut question = question(turns);
        question.system = "Short.".into();
        let body = question.body().unwrap();
        let found = scan(Endpoint::Messages, &body).unwrap();
        assert_eq!((found.stream, found.limit, found.media.images, found.media.files), (true, Some(100), 1, 0));
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["messages"].as_array().unwrap().len(), 3);
        assert_eq!(value["messages"][1]["content"], "Ya.");
        assert_eq!(value["messages"][2]["content"][2]["text"], "Apa ini?");
        assert_eq!(value["system"], "Short.");
        let count: Value = serde_json::from_slice(&question.body_to_count().unwrap()).unwrap();
        assert!(count.get("stream").is_none() && count.get("max_tokens").is_none());
    }

    #[test]
    fn nothing_is_sent_without_a_question() {
        for turns in [vec![], vec![Turn::user("  ")], vec![Turn::user("a"), Turn::assistant("b")]] {
            assert!(matches!(question(turns).body(), Err(Error::Wrong(_))));
        }
        let mut long = question(vec![Turn::user("a")]);
        long.model = "m".repeat(101);
        assert!(long.body().is_err());
    }

    #[test]
    fn a_body_over_the_limit_is_refused_here() {
        let files = (0..6)
            .map(|_| {
                let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
                bytes.resize(6 * 1024 * 1024, 1);
                Attachment::from_bytes("a.png", bytes).unwrap()
            })
            .collect();
        let error = question(vec![Turn::user("x").with(files)]).body().unwrap_err();
        assert!(error.to_string().contains("32 MB"));
    }

    #[test]
    fn the_usual_length_fits_the_model() {
        assert_eq!((usual_longest(8_000), usual_longest(128_000), usual_longest(0)), (8_000, 16_000, 1));
    }
}
