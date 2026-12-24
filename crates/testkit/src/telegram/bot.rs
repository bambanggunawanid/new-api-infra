use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio::time::Instant;

use super::{refused, rules};
use crate::net::{Call, Fault, Faults, PATIENCE, Reply, json_answer, lock};

/// `date` of every message.
const DATE: i64 = 1_798_009_200;
const MOST_UPDATES: usize = 100;
/// A bot can fetch files of at most 20 MB.
const LARGEST_FILE: usize = 20 << 20;
const MOST_CALLS: usize = 10_000;

/// One call of a method, as the bot made it.
#[derive(Clone, Debug)]
pub struct TelegramCall {
    /// `sendMessage`
    pub method: String,
    /// The fields. Files of a form are named by their size.
    pub body: Value,
    /// Files that were sent along, by field.
    pub files: Vec<(String, Bytes)>,
    /// What was answered.
    pub answer: Value,
    /// When the call arrived.
    pub at: Instant,
}

impl TelegramCall {
    /// Whether it worked.
    pub fn ok(&self) -> bool {
        self.answer["ok"] == true
    }
}

/// Something that goes wrong with one method.
#[derive(Clone, Debug)]
pub enum TelegramTrouble {
    /// 429 with `retry_after` in seconds.
    TooMany(u64),
    /// Any refusal, for example 400 "message to edit not found".
    Refuse(u16, String),
    /// A failure of the connection or the service.
    Net(Fault),
}

#[derive(Default)]
struct Books {
    updates: VecDeque<Value>,
    next_update: i64,
    next_message: i64,
    polling: bool,
    /// People who have written to the bot, and those of them who have blocked it.
    chats: HashSet<i64>,
    blocked: HashSet<i64>,
    /// The bot's messages as they stand now, by chat and number.
    messages: BTreeMap<(i64, i64), Value>,
    /// Presses of buttons that wait for an answer.
    presses: HashSet<String>,
    files: HashMap<String, Bytes>,
    calls: VecDeque<TelegramCall>,
    refusals: Vec<(String, TelegramTrouble)>,
    /// When the bot last wrote to a chat, if its pace is watched.
    pace: Option<HashMap<i64, Instant>>,
}

struct Inner {
    token: &'static str,
    name: &'static str,
    books: Mutex<Books>,
    faults: Faults<String>,
    news: watch::Sender<usize>,
    called: watch::Sender<usize>,
}

/// One bot of a [`super::MockTelegram`], seen from Telegram's side: what people do, and what the bot did.
#[derive(Clone)]
pub struct TelegramBot(Arc<Inner>);

impl std::fmt::Debug for TelegramBot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "TelegramBot(@{})", self.0.name)
    }
}

/// Frees the place of the poller, also when the bot goes away in the middle.
struct Poller<'a>(&'a Inner);

impl Drop for Poller<'_> {
    fn drop(&mut self) {
        lock(&self.0.books).polling = false;
    }
}

type Outcome = Result<Value, (u16, String, Value)>;

fn no<T>(code: u16, text: &str) -> Result<T, (u16, String, Value)> {
    Err((code, text.to_owned(), Value::Null))
}

impl TelegramBot {
    pub(super) fn new(token: &'static str, name: &'static str) -> Self {
        Self(Arc::new(Inner {
            token,
            name,
            books: Mutex::new(Books { next_update: 1_000, next_message: 1, ..Books::default() }),
            faults: Faults::default(),
            news: watch::Sender::new(0),
            called: watch::Sender::new(0),
        }))
    }

    /// The token that belongs into the settings of the bot.
    pub fn token(&self) -> &'static str {
        self.0.token
    }

    /// The name without the @.
    pub fn username(&self) -> &'static str {
        self.0.name
    }

    // What people do.

    /// Hands any update to the bot; `update_id` is added.
    pub fn push(&self, mut update: Value) {
        let mut books = lock(&self.0.books);
        update["update_id"] = books.next_update.into();
        books.next_update += 1;
        books.updates.push_back(update);
        drop(books);
        self.0.news.send_modify(|n| *n += 1);
    }

    /// Lets the bot write to a person who has not written yet, as if the chat was opened long ago.
    pub fn knows(&self, chat: i64) {
        lock(&self.0.books).chats.insert(chat);
    }

    fn message(&self, chat: i64, language: &str, content: &[(&str, Value)]) -> i64 {
        let mut books = lock(&self.0.books);
        books.chats.insert(chat);
        books.next_message += 1;
        let number = books.next_message;
        drop(books);
        let mut message = json!({
            "message_id": number, "date": DATE, "chat": {"id": chat, "type": "private", "first_name": "Rina"},
            "from": {"id": chat, "is_bot": false, "first_name": "Rina", "language_code": language},
        });
        for (key, value) in content {
            message[*key] = value.clone();
        }
        self.push(json!({"message": message}));
        number
    }

    /// Somebody writes to the bot. The chat number is also the number of the person. Returns the message's number.
    pub fn user_says(&self, chat: i64, text: &str) -> i64 {
        self.user_says_in(chat, "id", text)
    }

    /// The same from a person whose app has this language.
    pub fn user_says_in(&self, chat: i64, language: &str, text: &str) -> i64 {
        let mut content = vec![("text", json!(text))];
        if text.starts_with('/') {
            let length = text.split(' ').next().unwrap_or_default().chars().count();
            content.push(("entities", json!([{"type": "bot_command", "offset": 0, "length": length}])));
        }
        self.message(chat, language, &content)
    }

    /// Somebody sends a picture. Telegram offers it in two sizes; the larger one has these bytes.
    pub fn user_sends_photo(&self, chat: i64, bytes: impl Into<Bytes>, caption: &str) -> i64 {
        let bytes = bytes.into();
        let small = self.add_file(bytes.slice(..bytes.len() / 2));
        let size = bytes.len();
        let large = self.add_file(bytes);
        let photo = json!([
            {"file_id": small, "file_unique_id": "s", "width": 90, "height": 90, "file_size": size / 2},
            {"file_id": large, "file_unique_id": "l", "width": 800, "height": 800, "file_size": size},
        ]);
        self.message(chat, "id", &[("photo", photo), ("caption", json!(caption))])
    }

    /// Somebody sends a file.
    pub fn user_sends_document(&self, chat: i64, name: &str, kind: &str, bytes: impl Into<Bytes>) -> i64 {
        let bytes = bytes.into();
        let size = bytes.len();
        let file = self.add_file(bytes);
        let document =
            json!({"file_id": file, "file_unique_id": "d", "file_name": name, "mime_type": kind, "file_size": size});
        self.message(chat, "id", &[("document", document)])
    }

    /// Somebody presses a button of one of the bot's messages. Returns the number of the press.
    pub fn user_presses(&self, chat: i64, message: i64, data: &str) -> String {
        let mut books = lock(&self.0.books);
        let press = format!("press{}", books.next_update);
        books.presses.insert(press.clone());
        let shown = books.messages.get(&(chat, message)).cloned().unwrap_or(Value::Null);
        drop(books);
        self.push(json!({"callback_query": {
            "id": press, "chat_instance": "1", "data": data, "message": shown,
            "from": {"id": chat, "is_bot": false, "first_name": "Rina", "language_code": "id"},
        }}));
        press
    }

    /// Somebody presses Telegram's own Stop button on a draft.
    pub fn user_presses_stop(&self, chat: i64, draft: i64) {
        self.push(json!({"stopped_message_generation": {"chat": {"id": chat, "type": "private"}, "draft_id": draft}}));
    }

    /// Somebody blocks the bot: from now on it gets 403.
    pub fn user_blocks(&self, chat: i64) {
        lock(&self.0.books).blocked.insert(chat);
        self.membership(chat, "member", "kicked");
    }

    /// Somebody lets the bot write again.
    pub fn user_unblocks(&self, chat: i64) {
        lock(&self.0.books).blocked.remove(&chat);
        self.membership(chat, "kicked", "member");
    }

    fn membership(&self, chat: i64, before: &str, after: &str) {
        self.push(json!({"my_chat_member": {
            "chat": {"id": chat, "type": "private"}, "from": {"id": chat, "is_bot": false, "first_name": "Rina"},
            "date": DATE, "old_chat_member": {"status": before}, "new_chat_member": {"status": after},
        }}));
    }

    /// Keeps a file that the bot can fetch with `getFile`. Returns its `file_id`.
    pub fn add_file(&self, bytes: impl Into<Bytes>) -> String {
        let mut books = lock(&self.0.books);
        let id = format!("file{}", books.files.len() + 1);
        books.files.insert(id.clone(), bytes.into());
        id
    }

    // What goes wrong.

    /// The next call of a method goes wrong. Several troubles are met one after the other.
    pub fn trouble(&self, method: &str, trouble: TelegramTrouble) {
        match trouble {
            TelegramTrouble::Net(fault) => self.0.faults.once(method.to_owned(), fault),
            refusal => lock(&self.0.books).refusals.push((method.to_owned(), refusal)),
        }
    }

    /// From now on more than one message a second to the same chat gets 429, as Telegram warns.
    pub fn watch_the_pace(&self) {
        lock(&self.0.books).pace = Some(HashMap::new());
    }

    // What the bot did.

    /// Every call, oldest first.
    pub fn all_calls(&self) -> Vec<TelegramCall> {
        lock(&self.0.books).calls.iter().cloned().collect()
    }

    /// The calls of one method.
    pub fn calls(&self, method: &str) -> Vec<TelegramCall> {
        self.all_calls().into_iter().filter(|call| call.method == method).collect()
    }

    /// Waits for the n-th call of a method (counted from 1), refused ones included.
    pub async fn wait_for(&self, method: &str, number: usize) -> TelegramCall {
        let mut called = self.0.called.subscribe();
        let look = async {
            loop {
                called.borrow_and_update();
                if let Some(call) = self.calls(method).into_iter().nth(number.max(1) - 1) {
                    return call;
                }
                // The sender lives in `self`, so this cannot fail.
                let _ = called.changed().await;
            }
        };
        match tokio::time::timeout(PATIENCE, look).await {
            Ok(call) => call,
            Err(_) => {
                let seen: Vec<String> = self.all_calls().into_iter().map(|call| call.method).collect();
                panic!("no call {number} of {method} within {PATIENCE:?}; there were {seen:?}");
            }
        }
    }

    /// The bot's messages in a chat as they look now, after all edits.
    pub fn chat(&self, chat: i64) -> Vec<Value> {
        let books = lock(&self.0.books);
        books.messages.range((chat, i64::MIN)..=(chat, i64::MAX)).map(|(_, message)| message.clone()).collect()
    }

    // The service itself.

    pub(super) fn file(&self, path: &str) -> Option<Bytes> {
        lock(&self.0.books).files.get(path.strip_prefix("files/")?).cloned()
    }

    pub(super) async fn handle(&self, method: &str, call: &Call) -> Reply {
        let (body, files) = read(call).await;
        let mut waited = None;
        if method == "getUpdates" {
            waited = Some(match rules::check(method, &body) {
                Ok(()) => self.poll(&body).await,
                Err((code, text)) => no(code, &text),
            });
        }
        let work = || {
            let outcome = match waited {
                Some(outcome) => outcome,
                None => self.act(method, &body, &files),
            };
            let (status, answer) = match outcome {
                Ok(result) => (200, json!({"ok": true, "result": result})),
                Err((code, text, parameters)) => (code, refused(code, &text, &parameters)),
            };
            self.remember(TelegramCall { method: method.to_owned(), body, files, answer: answer.clone(), at: call.at });
            json_answer(status, &answer)
        };
        self.0.faults.run(method.to_owned(), work).await
    }

    fn remember(&self, call: TelegramCall) {
        let mut books = lock(&self.0.books);
        if books.calls.len() >= MOST_CALLS {
            books.calls.pop_front();
        }
        books.calls.push_back(call);
        drop(books);
        self.0.called.send_modify(|n| *n += 1);
    }

    /// `getUpdates`: an offset confirms older updates, a second poller gets 409.
    async fn poll(&self, body: &Value) -> Outcome {
        let offset = body["offset"].as_i64().unwrap_or(0);
        let most = body["limit"].as_u64().and_then(|n| usize::try_from(n).ok()).unwrap_or(MOST_UPDATES);
        let time = Duration::from_secs(body["timeout"].as_u64().unwrap_or(0));
        if let Some(refusal) = self.scripted("getUpdates") {
            return refusal;
        }
        {
            let mut books = lock(&self.0.books);
            if books.polling {
                return no(
                    409,
                    "Conflict: terminated by other getUpdates request; make sure that only one bot instance is running",
                );
            }
            books.polling = true;
            books.updates.retain(|update| update["update_id"].as_i64().unwrap_or(0) >= offset);
        }
        let _place = Poller(&self.0);
        let wanted: Option<Vec<&str>> =
            body["allowed_updates"].as_array().map(|all| all.iter().filter_map(Value::as_str).collect());
        let fits = |update: &Value| {
            wanted.as_ref().is_none_or(|all| all.is_empty() || all.iter().any(|kind| update.get(*kind).is_some()))
        };
        let end = Instant::now() + time;
        let mut news = self.0.news.subscribe();
        loop {
            news.borrow_and_update();
            let found: Vec<Value> = lock(&self.0.books)
                .updates
                .iter()
                .filter(|update| fits(update))
                .take(most.clamp(1, MOST_UPDATES))
                .cloned()
                .collect();
            if !found.is_empty() || tokio::time::timeout_at(end, news.changed()).await.is_err() {
                return Ok(found.into());
            }
        }
    }

    /// A refusal that the test has ordered for this method.
    fn scripted(&self, method: &str) -> Option<Outcome> {
        let mut books = lock(&self.0.books);
        let at = books.refusals.iter().position(|(name, _)| name == method)?;
        match books.refusals.remove(at).1 {
            TelegramTrouble::TooMany(seconds) => Some(too_many(seconds)),
            TelegramTrouble::Refuse(code, text) => Some(no(code, &text)),
            TelegramTrouble::Net(_) => None,
        }
    }

    fn act(&self, method: &str, body: &Value, files: &[(String, Bytes)]) -> Outcome {
        rules::check(method, body).map_err(|(code, text)| (code, text, Value::Null))?;
        if let Some(refusal) = self.scripted(method) {
            return refusal;
        }
        let mut books = lock(&self.0.books);
        if let Some(chat) = body["chat_id"].as_i64() {
            if books.blocked.contains(&chat) {
                return no(403, "Forbidden: bot was blocked by the user");
            }
            if !books.chats.contains(&chat) {
                return no(400, "Bad Request: chat not found");
            }
            if matches!(method, "sendMessage" | "sendRichMessage" | "sendPhoto" | "sendDocument")
                && let Some(pace) = &mut books.pace
            {
                let now = Instant::now();
                if pace.get(&chat).is_some_and(|last| now - *last < Duration::from_secs(1)) {
                    return too_many(1);
                }
                pace.insert(chat, now);
            }
        }
        match method {
            "getMe" => Ok(json!({
                "id": 123_456_789, "is_bot": true, "first_name": "Mock", "username": self.0.name,
                "can_join_groups": false, "supports_inline_queries": false,
            })),
            "getWebhookInfo" => Ok(json!({"url": "", "pending_update_count": books.updates.len()})),
            "sendMessage" | "sendRichMessage" => Ok(books.write(body, &[])),
            "sendPhoto" | "sendDocument" => {
                let field = if method == "sendPhoto" { "photo" } else { "document" };
                let sent = files.iter().find(|(name, _)| name == field).map(|(_, bytes)| bytes.clone());
                let known = body[field].as_str().filter(|id| books.files.contains_key(*id)).map(str::to_owned);
                let id = match (sent, known) {
                    (Some(bytes), _) if bytes.is_empty() => return no(400, "Bad Request: file must be non-empty"),
                    (Some(bytes), _) => {
                        let id = format!("file{}", books.files.len() + 1);
                        books.files.insert(id.clone(), bytes);
                        id
                    }
                    (None, Some(id)) => id,
                    (None, None) => return no(400, &format!("Bad Request: there is no {field} in the request")),
                };
                Ok(books.write(body, &[(field, json!([{"file_id": id}]))]))
            }
            "editMessageText" | "editMessageCaption" | "editMessageReplyMarkup" => books.edit(body),
            // A new picture with its caption. The file stands in the field that `media.media` names.
            "editMessageMedia" => {
                let named = body["media"]["media"].as_str().unwrap_or_default().trim_start_matches("attach://");
                let Some((_, bytes)) = files.iter().find(|(name, _)| name == named) else {
                    return no(400, "Bad Request: there is no such file in the request");
                };
                let id = format!("file{}", books.files.len() + 1);
                books.files.insert(id.clone(), bytes.clone());
                let key = (body["chat_id"].as_i64().unwrap_or(0), body["message_id"].as_i64().unwrap_or(0));
                if let Some(message) = books.messages.get_mut(&key) {
                    message["photo"] = json!([{"file_id": id}]);
                }
                let mut body = body.clone();
                body["caption"] = body["media"]["caption"].clone();
                books.edit(&body)
            }
            "deleteMessage" => {
                let key = (body["chat_id"].as_i64().unwrap_or(0), body["message_id"].as_i64().unwrap_or(0));
                match books.messages.remove(&key) {
                    Some(_) => Ok(true.into()),
                    None => no(400, "Bad Request: message to delete not found"),
                }
            }
            "answerCallbackQuery" => {
                if books.presses.remove(body["callback_query_id"].as_str().unwrap_or_default()) {
                    Ok(true.into())
                } else {
                    no(400, "Bad Request: query is too old and response timeout expired or query ID is invalid")
                }
            }
            "getFile" => {
                let id = body["file_id"].as_str().unwrap_or_default();
                match books.files.get(id) {
                    None => no(400, "Bad Request: invalid file_id"),
                    Some(bytes) if bytes.len() > LARGEST_FILE => no(400, "Bad Request: file is too big"),
                    Some(bytes) => {
                        Ok(json!({"file_id": id, "file_size": bytes.len(), "file_path": format!("files/{id}")}))
                    }
                }
            }
            // Drafts and settings leave nothing behind.
            _ => Ok(true.into()),
        }
    }
}

fn too_many(seconds: u64) -> Outcome {
    Err((429, format!("Too Many Requests: retry after {seconds}"), json!({"retry_after": seconds})))
}

impl Books {
    /// Adds a message of the bot.
    fn write(&mut self, body: &Value, more: &[(&str, Value)]) -> Value {
        let chat = body["chat_id"].as_i64().unwrap_or(0);
        self.next_message += 1;
        let mut message = json!({
            "message_id": self.next_message, "date": DATE, "chat": {"id": chat, "type": "private"},
            "from": {"id": 123_456_789, "is_bot": true, "first_name": "Mock"},
        });
        for field in ["text", "rich_message", "entities", "caption", "caption_entities", "reply_markup"] {
            if let Some(value) = body.get(field) {
                message[field] = value.clone();
            }
        }
        for (field, value) in more {
            message[*field] = value.clone();
        }
        self.messages.insert((chat, self.next_message), message.clone());
        message
    }

    fn edit(&mut self, body: &Value) -> Outcome {
        let key = (body["chat_id"].as_i64().unwrap_or(0), body["message_id"].as_i64().unwrap_or(0));
        let Some(message) = self.messages.get_mut(&key) else {
            return no(400, "Bad Request: message to edit not found");
        };
        let before = message.clone();
        for field in ["text", "rich_message", "entities", "caption", "caption_entities"] {
            if let Some(value) = body.get(field) {
                message[field] = value.clone();
            }
        }
        // An edit without buttons takes them away.
        match body.get("reply_markup") {
            Some(markup) => message["reply_markup"] = markup.clone(),
            None => {
                message.as_object_mut().map(|fields| fields.shift_remove("reply_markup"));
            }
        }
        if *message == before {
            return no(
                400,
                "Bad Request: message is not modified: specified new message content and reply markup are exactly the \
                 same as a current content and reply markup of the message",
            );
        }
        Ok(message.clone())
    }
}

/// The fields of a call: JSON, a form, or a form with files.
async fn read(call: &Call) -> (Value, Vec<(String, Bytes)>) {
    let kind = call.header("content-type").unwrap_or_default();
    let mut files = Vec::new();
    let mut fields = Vec::new();
    if let Ok(boundary) = multer::parse_boundary(&kind) {
        let body = call.body.clone();
        let stream = futures_util::stream::once(async move { Ok::<_, std::convert::Infallible>(body) });
        let mut form = multer::Multipart::new(stream, boundary);
        while let Ok(Some(field)) = form.next_field().await {
            let (name, is_file) = (field.name().unwrap_or_default().to_owned(), field.file_name().is_some());
            let bytes = field.bytes().await.unwrap_or_default();
            if is_file {
                files.push((name, bytes));
            } else {
                fields.push((name, String::from_utf8_lossy(&bytes).into_owned()));
            }
        }
    } else if kind.starts_with("application/x-www-form-urlencoded") {
        fields = call.form();
    } else {
        let body = call.json();
        return (if body.is_object() { body } else { json!({}) }, files);
    }
    // In a form, numbers and objects are written as JSON.
    let value = |text: String| match serde_json::from_str::<Value>(&text) {
        Ok(value) if !value.is_string() => value,
        _ => Value::String(text),
    };
    let text_fields = ["text", "caption"];
    let body = fields
        .into_iter()
        .map(|(name, text)| {
            let value = if text_fields.contains(&name.as_str()) { Value::String(text) } else { value(text) };
            (name, value)
        })
        .collect::<serde_json::Map<_, _>>();
    (Value::Object(body), files)
}
