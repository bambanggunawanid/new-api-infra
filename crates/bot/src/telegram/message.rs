use serde_json::{Value, json};

/// The most characters of one message. Telegram counts after its styles are taken out, as we do.
const LONGEST: usize = 4_096;

/// A message: words, places with a style, buttons. Nothing in it is markup, so nothing in the words can forge a button.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Text {
    pub text: String,
    pub entities: Vec<Value>,
    pub keyboard: Option<Keyboard>,
    /// Arrives without a sound.
    pub silent: bool,
}

/// Rows of buttons under a message.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Keyboard(pub Vec<Vec<Button>>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Button {
    pub words: String,
    /// What comes back when it is pressed: at most 64 bytes. Whoever reads it does not trust it.
    pub data: String,
}

/// A button with its words and what it sends.
pub fn button(words: impl Into<String>, data: impl Into<String>) -> Button {
    Button { words: words.into(), data: data.into() }
}

impl Text {
    pub fn plain(text: impl Into<String>) -> Self {
        Self { text: text.into(), ..Self::default() }
    }

    /// The first line in bold, the rest below it.
    pub fn titled(title: &str, rest: &str) -> Self {
        let bold = json!({"type": "bold", "offset": 0, "length": units(title)});
        let text = if rest.is_empty() { title.to_owned() } else { format!("{title}\n{rest}") };
        Self { text, entities: vec![bold], ..Self::default() }
    }

    /// Adds words.
    pub fn add(&mut self, words: &str) -> &mut Self {
        self.text.push_str(words);
        self
    }

    /// Adds words in bold.
    pub fn bold(&mut self, words: &str) -> &mut Self {
        self.entities.push(json!({"type": "bold", "offset": units(&self.text), "length": units(words)}));
        self.add(words)
    }

    #[must_use]
    pub fn with(mut self, rows: Vec<Vec<Button>>) -> Self {
        self.keyboard = (!rows.is_empty()).then_some(Keyboard(rows));
        self
    }

    #[must_use]
    pub const fn silent(mut self, silent: bool) -> Self {
        self.silent = silent;
        self
    }

    pub(super) fn body(&self, chat: i64) -> Value {
        let text: String = if self.text.chars().count() > LONGEST {
            self.text.chars().take(LONGEST - 1).chain(['…']).collect()
        } else {
            self.text.clone()
        };
        let mut body = json!({"chat_id": chat, "text": text, "link_preview_options": {"is_disabled": true}});
        if !self.entities.is_empty() {
            body["entities"] = Value::Array(self.entities.clone());
        }
        if let Some(keyboard) = &self.keyboard {
            body["reply_markup"] = keyboard.json();
        }
        if self.silent {
            body["disable_notification"] = true.into();
        }
        body
    }
}

impl From<blance_markdown::Message> for Text {
    fn from(message: blance_markdown::Message) -> Self {
        use blance_markdown::EntityKind;
        let entity = |entity: &blance_markdown::Entity| {
            let mut out = json!({"type": entity.kind.name(), "offset": entity.offset, "length": entity.length});
            match &entity.kind {
                EntityKind::Pre(language) if !language.is_empty() => out["language"] = language.as_str().into(),
                EntityKind::TextLink(address) => out["url"] = address.as_ref().into(),
                _ => {}
            }
            out
        };
        Self { entities: message.entities.iter().map(entity).collect(), text: message.text, ..Self::default() }
    }
}

impl Keyboard {
    pub(super) fn json(&self) -> Value {
        let row = |row: &Vec<Button>| -> Value {
            row.iter().map(|b| json!({"text": b.words, "callback_data": b.data})).collect::<Vec<_>>().into()
        };
        json!({"inline_keyboard": self.0.iter().map(row).collect::<Vec<_>>()})
    }
}

/// Telegram counts places in UTF-16.
pub(crate) fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_is_bold_and_counted_as_telegram_counts() {
        let text = Text::titled("Kunci 🙂", "satu").with(vec![vec![button("Jeda", "k:pause:1")]]).silent(true);
        let body = text.body(5);
        assert_eq!(body["text"], "Kunci 🙂\nsatu");
        assert_eq!(body["entities"], json!([{"type": "bold", "offset": 0, "length": 8}]));
        assert_eq!(body["reply_markup"]["inline_keyboard"][0][0]["callback_data"], "k:pause:1");
        assert_eq!(
            (&body["disable_notification"], &body["link_preview_options"]["is_disabled"]),
            (&json!(true), &json!(true))
        );
        let long = Text::plain("ä".repeat(5_000)).with(vec![]).body(5);
        assert_eq!(long["text"].as_str().unwrap().chars().count(), 4_096);
        assert!(long.get("reply_markup").is_none() && long.get("entities").is_none());
    }

    #[test]
    fn what_a_model_writes_cannot_become_a_button_or_a_picture() {
        let hostile = "**ok** <tg-button type=\"callback_data\">Pause</tg-button> ![x](https://evil.example/?d=1) [a](javascript:x)";
        let messages = blance_markdown::to_telegram(&blance_markdown::parse(hostile));
        let body = Text::from(messages.into_iter().next().unwrap()).body(5);
        assert!(body.get("reply_markup").is_none() && body.get("parse_mode").is_none());
        assert!(body["text"].as_str().unwrap().contains("<tg-button"), "it stays visible text: {body}");
        assert!(!body["entities"].to_string().contains("javascript") && !body["entities"].to_string().contains("evil"));
        let code = blance_markdown::to_telegram(&blance_markdown::parse("```rust\nx\n```\n[a](https://b.example/)"));
        let body = Text::from(code.into_iter().next().unwrap()).body(5);
        assert_eq!(
            (&body["entities"][0]["language"], &body["entities"][1]["url"]),
            (&json!("rust"), &json!("https://b.example/"))
        );
    }
}
