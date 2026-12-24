//! Telegram's Bot API, as far as we use it: every method is one POST with one shape of answer.
//!
//! The token is part of every address. So no error of the HTTP library ever leaves this module, only our own words.

mod message;
mod outgoing;
mod pace;
mod poll;
mod update;

use std::sync::Arc;
use std::time::Duration;

use blance_common::{Secret, Stop};
use reqwest::multipart::{Form, Part};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::time::Instant;

pub use message::{Button, Text, button};
pub use poll::poll;
#[cfg(test)]
pub use update::{Chat, Document, PhotoSize};
pub use update::{Incoming, Person, Press, Update};

use pace::Pace;

use crate::Times;

/// For one ordinary call. `getUpdates` waits longer.
const PATIENCE: Duration = Duration::from_secs(20);
/// Files of 10 MB over a slow line.
const DOWNLOAD: Duration = Duration::from_secs(60);
/// How long a reply waits when Telegram says "not now" or cannot be reached, all pauses together.
const FOR_A_REPLY: Duration = Duration::from_secs(90);
/// The answer of a model is paid, so it waits longer.
const FOR_AN_ANSWER: Duration = Duration::from_secs(300);
/// What is still waiting when the program stops.
const AT_THE_END: Duration = Duration::from_secs(8);
/// Telegram never asks for more, and a wrong number must not break the clock.
const LONGEST_WAIT: Duration = Duration::from_secs(24 * 3_600);
/// No answer of the methods we use is near this, but a batch of 100 long messages can be large.
const LARGEST_ANSWER: usize = 8 << 20;

/// Why Telegram did not do something.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Trouble {
    #[error("too many messages: wait {} s", .0.as_secs())]
    TooMany(Duration),
    /// The person has blocked the bot, or there is no such chat any more.
    #[error("the chat is closed")]
    Closed,
    #[error("Telegram refused it with {code}: {says}")]
    Refused { code: u16, says: String },
    /// It certainly did not arrive.
    #[error("Telegram cannot be reached")]
    NotSent,
    /// The connection broke. It may have arrived.
    #[error("the connection to Telegram broke")]
    Unknown,
    #[error("the file is too large")]
    TooLarge,
}

/// One bot.
#[derive(Clone)]
pub struct Telegram(Arc<Inner>);

struct Inner {
    http: reqwest::Client,
    base: String,
    token: Secret<String>,
    pace: Pace,
    stop: Stop,
}

/// Without `ok` it is not Telegram that answers.
#[derive(Deserialize)]
struct Answer {
    ok: bool,
    #[serde(default)]
    result: Value,
    #[serde(default)]
    description: String,
    #[serde(default)]
    parameters: Parameters,
}

#[derive(Default, Deserialize)]
struct Parameters {
    retry_after: Option<u64>,
}

impl Telegram {
    /// `None`: the connections cannot be prepared, which only a broken build does.
    pub fn new(address: &str, token: Secret<String>, times: Times, stop: Stop) -> Option<Self> {
        let http = outgoing::client(address)?;
        let pace = Pace::new(times.person, times.group);
        Some(Self(Arc::new(Inner { http, base: address.to_owned(), token, pace, stop })))
    }

    fn url(&self, method: &str) -> String {
        format!("{}/bot{}/{method}", self.0.base, self.0.token.expose())
    }

    /// One call, once.
    pub async fn call<T: DeserializeOwned>(&self, method: &str, body: &Value) -> Result<T, Trouble> {
        self.call_within(method, body, PATIENCE).await
    }

    async fn call_within<T: DeserializeOwned>(&self, method: &str, body: &Value, time: Duration) -> Result<T, Trouble> {
        self.read(self.0.http.post(self.url(method)).json(body).timeout(time)).await
    }

    async fn read<T: DeserializeOwned>(&self, request: reqwest::RequestBuilder) -> Result<T, Trouble> {
        let mut response = request.send().await.map_err(|error| broken(&error))?;
        let code = response.status().as_u16();
        let mut body = Vec::new();
        while let Some(piece) = response.chunk().await.map_err(|_| Trouble::Unknown)? {
            if body.len() + piece.len() > LARGEST_ANSWER {
                return Err(Trouble::Unknown);
            }
            body.extend_from_slice(&piece);
        }
        match serde_json::from_slice::<Answer>(&body) {
            Ok(answer) if answer.ok => serde_json::from_value(answer.result).map_err(|_| Trouble::Unknown),
            Ok(answer) => Err(self.refusal(code, &answer)),
            // The page of a proxy, or half an answer.
            Err(_) if (200..300).contains(&code) || code >= 500 => Err(Trouble::Unknown),
            Err(_) => Err(Trouble::Refused { code, says: "an answer that is not JSON".to_owned() }),
        }
    }

    fn refusal(&self, code: u16, answer: &Answer) -> Trouble {
        let says = answer.description.as_str();
        let closed = ["chat not found", "user is deactivated", "PEER_ID_INVALID", "group chat was deleted"];
        match code {
            429 => {
                let wait = Duration::from_secs(answer.parameters.retry_after.unwrap_or(1).max(1));
                Trouble::TooMany(wait.min(LONGEST_WAIT))
            }
            403 => Trouble::Closed,
            400 if closed.iter().any(|part| says.contains(part)) => Trouble::Closed,
            _ => {
                let says: String = says.replace(self.0.token.expose().as_str(), "[token]").chars().take(200).collect();
                Trouble::Refused { code, says }
            }
        }
    }

    /// Tries a message until Telegram has taken it, for `patience` at most. What may have arrived already is not sent again.
    async fn deliver<T, F, R>(&self, chat: i64, patience: Duration, send: F) -> Result<T, Trouble>
    where
        F: FnMut() -> R,
        R: Future<Output = Result<T, Trouble>>,
    {
        let stop = &self.0.stop;
        tokio::select! {
            sent = self.try_until(chat, Instant::now() + patience, send) => sent,
            () = async { stop.stopping().await; tokio::time::sleep(AT_THE_END).await; } => Err(Trouble::NotSent),
        }
    }

    async fn try_until<T, F, R>(&self, chat: i64, end: Instant, mut send: F) -> Result<T, Trouble>
    where
        F: FnMut() -> R,
        R: Future<Output = Result<T, Trouble>>,
    {
        let mut failures = 0_u32;
        loop {
            self.0.pace.turn(chat, end).await.map_err(Trouble::TooMany)?;
            let trouble = match send().await {
                Ok(done) => return Ok(done),
                Err(trouble) => trouble,
            };
            match trouble {
                // Until then nothing goes to this chat, neither this message nor another.
                Trouble::TooMany(wait) => self.0.pace.hold(chat, wait),
                // It certainly did not arrive.
                Trouble::NotSent | Trouble::Refused { code: 500.., .. } => {
                    failures += 1;
                    let again = Instant::now() + Duration::from_secs(1 << failures.min(5));
                    if again > end {
                        return Err(trouble);
                    }
                    tokio::time::sleep_until(again).await;
                }
                _ => return Err(trouble),
            }
        }
    }

    /// Sends a message and gives its number.
    ///
    /// When Telegram does not like the styles, the same words go out without them.
    pub async fn send(&self, chat: i64, text: &Text) -> Result<i64, Trouble> {
        self.send_within(chat, text, FOR_A_REPLY).await
    }

    /// The same for the words of a model, which are paid.
    pub async fn send_answer(&self, chat: i64, text: &Text) -> Result<i64, Trouble> {
        self.send_within(chat, text, FOR_AN_ANSWER).await
    }

    /// The same with another patience for the pauses that Telegram asks for.
    pub async fn send_within(&self, chat: i64, text: &Text, patience: Duration) -> Result<i64, Trouble> {
        let body = text.body(chat);
        match self.deliver(chat, patience, || self.call::<Sent>("sendMessage", &body)).await {
            Err(Trouble::Refused { code: 400, says }) if !text.entities.is_empty() => {
                tracing::warn!(says, "styles were refused, sending plain words");
                let body = Text { entities: Vec::new(), ..text.clone() }.body(chat);
                self.deliver(chat, patience, || self.call::<Sent>("sendMessage", &body)).await
            }
            other => other,
        }
        .map(|sent| sent.message_id)
    }

    /// Changes a message. One that already looks like this counts as changed.
    pub async fn edit(&self, chat: i64, message: i64, text: &Text) -> Result<(), Trouble> {
        let mut body = text.body(chat);
        body["message_id"] = message.into();
        if let Some(fields) = body.as_object_mut() {
            fields.remove("disable_notification");
        }
        as_changed(self.deliver(chat, FOR_A_REPLY, || self.call::<Value>("editMessageText", &body)).await)
    }

    /// Sends a picture with a sentence under it, and gives the number of the message.
    pub async fn send_picture(&self, chat: i64, png: &[u8], caption: &Text) -> Result<i64, Trouble> {
        let send = || {
            let mut form = Form::new()
                .text("chat_id", chat.to_string())
                .text("caption", caption.text.clone())
                .part("photo", picture(png));
            if let Some(keyboard) = &caption.keyboard {
                form = form.text("reply_markup", keyboard.json().to_string());
            }
            self.post_form::<Sent>("sendPhoto", form)
        };
        self.deliver(chat, FOR_A_REPLY, send).await.map(|sent| sent.message_id)
    }

    /// Puts a new picture and sentence into a message that has a picture.
    pub async fn edit_picture(&self, chat: i64, message: i64, png: &[u8], caption: &Text) -> Result<(), Trouble> {
        let media = json!({"type": "photo", "media": "attach://picture", "caption": caption.text}).to_string();
        let send = || {
            let mut form = Form::new()
                .text("chat_id", chat.to_string())
                .text("message_id", message.to_string())
                .text("media", media.clone())
                .part("picture", picture(png));
            if let Some(keyboard) = &caption.keyboard {
                form = form.text("reply_markup", keyboard.json().to_string());
            }
            self.post_form::<Value>("editMessageMedia", form)
        };
        as_changed(self.deliver(chat, FOR_A_REPLY, send).await)
    }

    async fn post_form<T: DeserializeOwned>(&self, method: &str, form: Form) -> Result<T, Trouble> {
        self.read(self.0.http.post(self.url(method)).multipart(form).timeout(DOWNLOAD)).await
    }

    /// Shows a text that is still being written, with Telegram's own Stop button. Tried once: the next one is newer.
    pub async fn draft(&self, chat: i64, draft: i64, text: &Text) -> Result<(), Trouble> {
        let mut body = json!({"chat_id": chat, "draft_id": draft, "text": text.text, "can_stop": true});
        if !text.entities.is_empty() {
            body["entities"] = Value::Array(text.entities.clone());
        }
        self.call::<Value>("sendMessageDraft", &body).await.map(|_| ())
    }

    /// Ends the waiting of a pressed button, with a word that shows for a moment.
    pub async fn answer(&self, press: &str, words: Option<&str>) {
        let mut body = json!({"callback_query_id": press});
        if let Some(words) = words {
            body["text"] = words.chars().take(200).collect::<String>().into();
        }
        if let Err(error) = self.call::<Value>("answerCallbackQuery", &body).await {
            tracing::debug!(%error, "a press was not answered");
        }
    }

    /// Fetches a file of at most `most` bytes into memory.
    pub async fn file(&self, id: &str, most: usize) -> Result<Vec<u8>, Trouble> {
        #[derive(Deserialize)]
        struct Place {
            #[serde(default)]
            file_size: u64,
            file_path: String,
        }
        let place: Place = self.call("getFile", &json!({"file_id": id})).await?;
        if usize::try_from(place.file_size).map_or(true, |size| size > most) {
            return Err(Trouble::TooLarge);
        }
        // It would change the address.
        if place.file_path.contains(['?', '#']) || place.file_path.contains("..") {
            return Err(Trouble::Unknown);
        }
        let url = format!("{}/file/bot{}/{}", self.0.base, self.0.token.expose(), place.file_path);
        let mut response = self.0.http.get(url).timeout(DOWNLOAD).send().await.map_err(|error| broken(&error))?;
        if !response.status().is_success() {
            return Err(Trouble::Refused { code: response.status().as_u16(), says: "no such file".to_owned() });
        }
        let mut bytes = Vec::new();
        while let Some(piece) = response.chunk().await.map_err(|_| Trouble::Unknown)? {
            if bytes.len() + piece.len() > most {
                return Err(Trouble::TooLarge);
            }
            bytes.extend_from_slice(&piece);
        }
        Ok(bytes)
    }
}

#[derive(Deserialize)]
struct Sent {
    message_id: i64,
}

fn picture(png: &[u8]) -> Part {
    let part = Part::bytes(png.to_vec()).file_name("balance.png");
    // The kind is a constant that is always right.
    part.mime_str("image/png").unwrap_or_else(|_| Part::bytes(png.to_vec()).file_name("balance.png"))
}

fn as_changed(result: Result<Value, Trouble>) -> Result<(), Trouble> {
    match result {
        Err(Trouble::Refused { says, .. }) if says.contains("message is not modified") => Ok(()),
        other => other.map(|_| ()),
    }
}

/// Our own words. The library's text contains the address, and that contains the token.
fn broken(error: &reqwest::Error) -> Trouble {
    if error.is_connect() || error.is_builder() { Trouble::NotSent } else { Trouble::Unknown }
}
