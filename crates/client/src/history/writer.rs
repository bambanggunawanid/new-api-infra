use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::time::Duration;

use blance_common::{Id, Ms, Req, SharedClock, random_base62};

use super::folder::LARGEST_FILE;
use super::line::{Line, VERSION, parse, write};
use super::{Conversation, End, FileRef, HistoryError, Meta, is_id};
use crate::files::{Lock, Temporary, make_folder, private, sync_folder};

/// How often the text so far is written while an answer arrives.
const PART_PAUSE: Duration = Duration::from_secs(1);
/// Below this it is not worth writing a file again.
const SMALL: usize = 16 * 1024;

/// Writes in one conversation and keeps other programs from doing so while it lives.
pub struct Writer {
    path: PathBuf,
    file: File,
    /// The length of the file as we know it. All of it is whole lines.
    length: u64,
    conversation: Conversation,
    last_part: Option<Ms>,
    /// The file is new and holds no question yet.
    empty: bool,
    clock: SharedClock,
    /// Given back last, after the file is closed.
    _lock: Lock,
}

/// A new question.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NewQuestion {
    /// `None`: one is made.
    pub id: Option<String>,
    /// The answer it follows; `None` at the beginning of a conversation.
    pub parent: Option<String>,
    pub text: String,
    pub files: Vec<FileRef>,
}

/// What is about to be sent to a model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    Question(NewQuestion),
    /// Another answer to this question.
    Again(String),
}

impl Writer {
    pub(super) fn create(
        path: PathBuf,
        lock: Lock,
        id: &str,
        meta: &Meta,
        clock: SharedClock,
    ) -> Result<Self, HistoryError> {
        if let Some(folder) = path.parent() {
            make_folder(folder)?;
        }
        let file = private().read(true).write(true).create_new(true).open(&path)?;
        let conversation = Conversation::build(id, &parse(&[], false));
        let mut writer = Self { path, file, length: 0, conversation, last_part: None, empty: true, clock, _lock: lock };
        let head = Line::Head { v: VERSION, id: id.to_owned(), at: writer.clock.now() };
        writer.append(&[head, Line::Meta(meta.clone())], false)?;
        Ok(writer)
    }

    pub(super) fn open(path: PathBuf, lock: Lock, id: &str, clock: SharedClock) -> Result<Self, HistoryError> {
        let mut file = match private().read(true).write(true).open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(HistoryError::Missing(id.to_owned()));
            }
            Err(error) => return Err(error.into()),
        };
        let mut raw = Vec::new();
        (&mut file).take(LARGEST_FILE + 1).read_to_end(&mut raw)?;
        if raw.len() as u64 > LARGEST_FILE {
            return Err(HistoryError::TooLarge);
        }
        let parsed = parse(&raw, false);
        if let Some(why) = parsed.read_only {
            return Err(HistoryError::ReadOnly(why));
        }
        if parsed.lines.is_empty() {
            return Err(HistoryError::ReadOnly(super::ReadOnly::Damaged { line: 1 }));
        }
        // We hold the lock, so a line without an end is the rest of a crash and nobody is writing it.
        if parsed.whole < raw.len() {
            file.set_len(parsed.whole as u64)?;
        }
        let conversation = Conversation::build(id, &parsed);
        let length = parsed.whole as u64;
        Ok(Self { path, file, length, conversation, last_part: None, empty: false, clock, _lock: lock })
    }

    /// The conversation with everything that was written.
    pub const fn conversation(&self) -> &Conversation {
        &self.conversation
    }

    /// Writes the head again: name, model, pinned, archived.
    ///
    /// # Errors
    /// The file cannot be written. It is then as before.
    pub fn set_meta(&mut self, meta: &Meta) -> Result<(), HistoryError> {
        let meta = Meta { title: super::safe_title(&meta.title), ..meta.clone() };
        if meta == self.conversation.meta { Ok(()) } else { self.append(&[Line::Meta(meta)], true) }
    }

    /// Writes down that a model is about to be asked, and waits until the disk has it. Only then may the request leave.
    /// Gives the ids of the question and of the answer. `answer` is for programs that make their own ids.
    ///
    /// # Errors
    /// The file cannot be written, or an id is wrong or taken.
    pub fn begin(&mut self, ask: Ask, answer: Option<&str>, model: &str) -> Result<(String, String), HistoryError> {
        let now = self.clock.now();
        let mut lines = Vec::with_capacity(2);
        let question = match ask {
            Ask::Question(new) => {
                let id = self.new_message_id(new.id.as_deref(), 'u')?;
                lines.push(Line::User {
                    id: id.clone(),
                    at: now,
                    text: new.text,
                    files: new.files,
                    parent: Some(new.parent.unwrap_or_default()),
                });
                id
            }
            Ask::Again(question) => match self.conversation.message(&question) {
                Some(message) if !message.is_answer() => question,
                _ => return Err(HistoryError::Files("there is no such question".to_owned())),
            },
        };
        let answer = self.new_message_id(answer, 'a')?;
        lines.push(Line::Started { id: answer.clone(), parent: question.clone(), model: model.to_owned(), at: now });
        self.append(&lines, true)?;
        self.empty = false;
        self.last_part = None;
        Ok((question, answer))
    }

    fn new_message_id(&self, wished: Option<&str>, letter: char) -> Result<String, HistoryError> {
        let id = wished.map_or_else(|| format!("{letter}{}", random_base62(10)), str::to_owned);
        if is_id(&id) && self.conversation.message(&id).is_none() {
            Ok(id)
        } else {
            Err(HistoryError::Files("an id is used twice".to_owned()))
        }
    }

    /// Notes the number that the server gave to the request.
    ///
    /// # Errors
    /// The file cannot be written.
    pub fn request(&mut self, answer: &str, request: Id<Req>) -> Result<(), HistoryError> {
        self.append(&[Line::Request { id: answer.to_owned(), request: request.to_string() }], true)
    }

    /// Writes the text so far, once a second at most, so call it for every piece. `true`: it was written.
    ///
    /// # Errors
    /// The file cannot be written.
    pub fn part(&mut self, answer: &str, text: &str) -> Result<bool, HistoryError> {
        let now = self.clock.now();
        if self.last_part.is_some_and(|last| now.since(last) < PART_PAUSE && now >= last) {
            return Ok(false);
        }
        self.last_part = Some(now);
        self.append(&[Line::Part { id: answer.to_owned(), text: text.to_owned() }], false)?;
        Ok(true)
    }

    /// Writes the end of an answer with its whole text, and waits until the disk has it.
    ///
    /// # Errors
    /// The file cannot be written.
    pub fn done(&mut self, answer: &str, text: &str, end: &End) -> Result<(), HistoryError> {
        let mut lines = Vec::with_capacity(2);
        let known = self.conversation.message(answer).map(|m| m.text.as_str());
        if known != Some(text) {
            lines.push(Line::Part { id: answer.to_owned(), text: text.to_owned() });
        }
        lines.push(done_line(answer, end));
        self.append(&lines, true)?;
        self.shrink();
        Ok(())
    }

    /// Adds a cost that was found later.
    ///
    /// # Errors
    /// The file cannot be written.
    pub fn settle(&mut self, answer: &str, end: &End) -> Result<(), HistoryError> {
        self.append(&[done_line(answer, end)], true)
    }

    fn append(&mut self, lines: &[Line], sync: bool) -> Result<(), HistoryError> {
        let mut raw = Vec::new();
        for line in lines {
            raw.extend(write(line)?);
        }
        let written = self.file.seek(SeekFrom::Start(self.length)).and_then(|_| self.file.write_all(&raw));
        let written = written.and_then(|()| if sync { self.file.sync_data() } else { Ok(()) });
        if let Err(error) = written {
            // Half a line must not stay in front of the next one, for example when the disk was full for a moment.
            let _ = self.file.set_len(self.length);
            return Err(error.into());
        }
        self.length += raw.len() as u64;
        self.conversation.take(lines);
        Ok(())
    }

    /// Every part repeats the text before it. When the repetitions are more than twice the texts themselves, the file is
    /// written again without them. All other lines stay byte for byte, also those of a newer program.
    fn shrink(&mut self) {
        let _ = self.try_shrink();
    }

    fn try_shrink(&mut self) -> std::io::Result<()> {
        let mut raw = Vec::new();
        self.file.seek(SeekFrom::Start(0))?;
        (&mut self.file).take(self.length).read_to_end(&mut raw)?;
        let parsed = parse(&raw, false);
        let mut last = std::collections::HashMap::new();
        let mut all = 0;
        for (at, (place, line)) in parsed.lines.iter().enumerate() {
            if let Some(Line::Part { id, .. }) = line {
                all += place.len();
                last.insert(id.clone(), (at, place.len()));
            }
        }
        let needed: usize = last.values().map(|(_, size)| size).sum();
        if all - needed <= (needed * 2).max(SMALL) {
            return Ok(());
        }
        let mut new = Vec::with_capacity(raw.len() - (all - needed));
        for (at, (place, line)) in parsed.lines.iter().enumerate() {
            let old =
                matches!(line, Some(Line::Part { id, .. }) if last.get(id).is_some_and(|(newest, _)| *newest != at));
            if !old {
                new.extend_from_slice(&raw[place.clone()]);
            }
        }
        let temporary = Temporary::beside(&self.path);
        let mut file = private().read(true).write(true).create_new(true).open(&temporary.0)?;
        file.write_all(&new)?;
        file.sync_all()?;
        fs::rename(&temporary.0, &self.path)?;
        std::mem::forget(temporary);
        if let Some(folder) = self.path.parent() {
            sync_folder(folder);
        }
        self.file = file;
        self.length = new.len() as u64;
        Ok(())
    }
}

fn done_line(answer: &str, end: &End) -> Line {
    Line::Done {
        id: answer.to_owned(),
        stop: end.stop.clone(),
        input: end.input_tokens,
        output: end.output_tokens,
        cost_idr_micro: end.cost,
        request: None,
        millis: end.millis,
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        if self.empty {
            let _ = fs::remove_file(&self.path);
        }
    }
}

impl std::fmt::Debug for Writer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Writer").field("path", &self.path).field("length", &self.length).finish_non_exhaustive()
    }
}
