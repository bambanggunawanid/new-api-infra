//! What Telegram tells a bot. Only the fields we use; everything unknown is ignored, so a new version of the API breaks
//! nothing.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::Value;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Update {
    pub update_id: i64,
    pub message: Option<Incoming>,
    pub callback_query: Option<Press>,
    pub my_chat_member: Option<Membership>,
    pub stopped_message_generation: Option<Stopped>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Chat {
    pub id: i64,
    #[serde(rename = "type")]
    pub kind: String,
}

impl Chat {
    pub fn is_private(&self) -> bool {
        self.kind == "private"
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Person {
    pub id: i64,
    pub is_bot: bool,
    pub first_name: String,
    pub last_name: String,
    pub username: String,
    pub language_code: String,
}

impl Person {
    /// `Rina Putri`. The website shows it apart from the user name, because anybody can write "(@rina)" into a first name.
    pub fn name(&self) -> String {
        short(&format!("{} {}", self.first_name, self.last_name))
    }

    /// `Rina Putri (@rina)`, for the operators.
    pub fn full_name(&self) -> String {
        let mut name = format!("{} {}", self.first_name, self.last_name).trim().to_owned();
        if !self.username.is_empty() {
            name.push_str(&format!(" (@{})", self.username));
        }
        short(&name)
    }
}

/// One line of at most 64 characters.
fn short(name: &str) -> String {
    blance_client::one_line(name.trim()).chars().take(64).collect()
}

/// A message to the bot, or one of its own under a button.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Incoming {
    pub message_id: i64,
    pub chat: Chat,
    pub from: Option<Person>,
    pub text: Option<String>,
    pub entities: Vec<Value>,
    pub caption: Option<String>,
    pub photo: Vec<PhotoSize>,
    pub document: Option<Document>,
    /// Several pictures or files sent at once. Each comes as a message of its own.
    pub media_group_id: Option<String>,
    /// Everything else, by the name that Telegram gives it.
    #[serde(flatten)]
    pub other: HashMap<String, Value>,
}

/// What a person can send and nobody here can read. What is in no list (a pinned message, a changed background) is told by
/// Telegram itself and nobody's question.
const UNREADABLE: &[&str] = &[
    "voice",
    "audio",
    "video",
    "video_note",
    "animation",
    "sticker",
    "live_photo",
    "paid_media",
    "story",
    "location",
    "venue",
    "contact",
    "poll",
    "dice",
    "game",
    "checklist",
];

impl Incoming {
    /// Something that nobody here can read: speech, film, stickers, places.
    pub fn is_unreadable(&self) -> bool {
        UNREADABLE.iter().any(|kind| self.other.get(*kind).is_some_and(|value| !value.is_null()))
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct PhotoSize {
    pub file_id: String,
    pub file_size: u64,
    pub width: u64,
    pub height: u64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Document {
    pub file_id: String,
    pub file_name: String,
    pub file_size: u64,
}

/// Somebody pressed a button.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Press {
    pub id: String,
    pub from: Person,
    pub message: Option<Incoming>,
    pub data: String,
}

/// Somebody blocked the bot, let it write again, or put it into a group.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Membership {
    pub chat: Chat,
    pub new_chat_member: Member,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Member {
    pub status: String,
}

/// Somebody pressed Telegram's own Stop button on a draft.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Stopped {
    pub chat: Chat,
    pub draft_id: i64,
}

impl Update {
    /// The chat it belongs to. Things of one chat are done one after the other.
    pub fn chat(&self) -> i64 {
        let message = |message: &Incoming| message.chat.id;
        self.message
            .as_ref()
            .map(message)
            .or_else(|| self.callback_query.as_ref().map(|press| press.message.as_ref().map_or(press.from.id, message)))
            .or_else(|| self.my_chat_member.as_ref().map(|member| member.chat.id))
            .or_else(|| self.stopped_message_generation.as_ref().map(|stopped| stopped.chat.id))
            .unwrap_or_default()
    }

    /// For the log: what kind it is, never what it says.
    pub const fn kind(&self) -> &'static str {
        match self {
            Self { message: Some(_), .. } => "message",
            Self { callback_query: Some(_), .. } => "press",
            Self { my_chat_member: Some(_), .. } => "membership",
            Self { stopped_message_generation: Some(_), .. } => "stop",
            _ => "other",
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn unknown_fields_and_kinds_do_no_harm() {
        let update: Update = serde_json::from_value(json!({"update_id": 5, "poll_answer": {"x": 1}})).unwrap();
        assert_eq!((update.chat(), update.kind()), (0, "other"));
        let pressed = json!({"update_id": 6, "callback_query": {"id": "p", "from": {"id": 9}, "data": "x", "game": 1}});
        let update: Update = serde_json::from_value(pressed).unwrap();
        assert_eq!((update.chat(), update.kind()), (9, "press"));
    }

    #[test]
    fn a_name_is_one_short_line() {
        let person = Person {
            first_name: "Rina\n\u{202e}".into(),
            last_name: "Putri".into(),
            username: "rina".into(),
            ..Person::default()
        };
        assert_eq!((person.name().as_str(), person.full_name().as_str()), ("Rina Putri", "Rina Putri (@rina)"));
        assert_eq!(Person { first_name: "x".repeat(200), ..Person::default() }.full_name().len(), 64);
    }
}
