use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use blance_common::{Ms, SharedClock, random_base62};
use blance_money::Micros;

use super::blobs::Blobs;
use super::line::{Line, VERSION, parse, write};
use super::writer::Writer;
use super::{Conversation, FileRef, HistoryError, Meta, ReadOnly, Said, is_id};
use crate::ask::Turn;
use crate::attach::Attachment;
use crate::files::{Lock, make_folder, read_at_most, write_private};
use crate::places::Places;

/// Years of talk in one conversation. A larger file is not ours.
pub(super) const LARGEST_FILE: u64 = 128 * 1024 * 1024;
/// How long a lock is waited for: [`History::is_busy`] of another program takes it for a moment.
const MOMENT: Duration = Duration::from_millis(100);
/// More files than this are not looked at.
const MOST_FILES: usize = 50_000;

/// Files of the desktop app that stand beside the conversations. They name attached files by their checksum.
pub const LISTS: [&str; 2] = ["presets.json", "drafts.json"];

/// The folder with all conversations.
#[derive(Clone)]
pub struct History {
    folder: PathBuf,
    clock: SharedClock,
}

/// A conversation in a list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Head {
    pub id: String,
    pub meta: Meta,
    pub changed_at: Ms,
    pub cost: Micros,
    pub questions: usize,
    /// An answer in it has no end, or no cost although the server gave it a number: [`Conversation::open_answers`].
    pub open: bool,
    pub read_only: Option<ReadOnly>,
}

impl History {
    /// The shared folder, or the one from the settings. Nothing is made before something is written.
    pub fn new(places: &Places, own_folder: Option<&Path>, clock: SharedClock) -> Self {
        Self { folder: own_folder.unwrap_or(&places.data).to_owned(), clock }
    }

    /// The folder that holds everything, for the settings page.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Every conversation with the time of its last change, to notice what another program has written.
    ///
    /// # Errors
    /// The folder cannot be read.
    pub fn stamps(&self) -> Result<Vec<(String, SystemTime)>, HistoryError> {
        Ok(self.files()?.into_iter().map(|(id, _, modified)| (id, modified)).collect())
    }

    /// Whether this folder holds conversations already.
    pub fn is_in_use(&self) -> bool {
        self.conversations().is_dir()
    }

    /// Takes everything to another folder, and gives the history there. What is there already stays, so a move that was
    /// interrupted can be done again. The old folder is emptied only after everything has arrived.
    ///
    /// # Errors
    /// [`HistoryError::Busy`] while an answer is written somewhere, or the new folder cannot be written. Everything is
    /// still in the old folder then.
    pub fn move_to(&self, folder: &Path) -> Result<Self, HistoryError> {
        let new = Self { folder: folder.to_owned(), clock: self.clock.clone() };
        // The same folder under two names would be copied onto itself and then deleted.
        make_folder(folder)?;
        if fs::canonicalize(folder)? == fs::canonicalize(&self.folder).unwrap_or_default() {
            return Ok(new);
        }
        let conversations = self.files()?;
        if conversations.iter().any(|(id, ..)| self.is_busy(id)) {
            return Err(HistoryError::Busy);
        }
        let blobs = fs::read_dir(self.folder.join("files")).into_iter().flatten().flatten();
        let blobs = blobs.filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file())).map(|entry| entry.path());
        let lists = LISTS.iter().map(|list| self.folder.join(list)).filter(|path| path.is_file());
        // What a conversation needs arrives before the conversation.
        let beside: Vec<PathBuf> = blobs.chain(lists).collect();
        for from in beside.iter().chain(conversations.iter().map(|(_, path, _)| path)) {
            self.copy_to(&new, from, false)?;
        }
        for (id, path, _) in &conversations {
            // Another program may have written meanwhile. What it is writing right now stays where it is.
            let Ok(_lock) = self.lock(id) else { continue };
            self.copy_to(&new, path, true)?;
            let _ = fs::remove_file(path);
            let _ = fs::remove_file(self.lock_path(id));
        }
        for path in &beside {
            let _ = fs::remove_file(path);
        }
        Ok(new)
    }

    /// Copies one file to the same place in another folder. A file that is there stays, unless `newer` and it is shorter.
    fn copy_to(&self, new: &Self, from: &Path, newer: bool) -> Result<(), HistoryError> {
        let Ok(inside) = from.strip_prefix(&self.folder) else { return Ok(()) };
        let (to, was) = (new.folder.join(inside), fs::metadata(from)?);
        if fs::metadata(&to).is_ok_and(|there| !newer || there.len() >= was.len()) {
            return Ok(());
        }
        if let Some(raw) = read_at_most(from, LARGEST_FILE)? {
            write_private(&to, &raw)?;
            // The list is in the order of these times.
            let _ = was.modified().and_then(|at| fs::File::options().write(true).open(&to)?.set_modified(at));
        }
        Ok(())
    }

    pub(super) fn now(&self) -> Ms {
        self.clock.now()
    }

    pub(super) fn conversations(&self) -> PathBuf {
        self.folder.join("conversations")
    }

    fn path(&self, id: &str) -> Result<PathBuf, HistoryError> {
        if is_id(id) {
            Ok(self.conversations().join(format!("{id}.jsonl")))
        } else {
            Err(HistoryError::Missing(crate::text::short_line(id, 80)))
        }
    }

    fn lock(&self, id: &str) -> Result<Lock, HistoryError> {
        Lock::take_within(&self.lock_path(id), MOMENT)?.ok_or(HistoryError::Busy)
    }

    fn lock_path(&self, id: &str) -> PathBuf {
        self.folder.join("locks").join(format!("{id}.lock"))
    }

    /// Begins a conversation. `id` is for programs that make their own; it must be new. Without a first question the
    /// file disappears again when the writer is dropped.
    ///
    /// # Errors
    /// The folder cannot be written, or the id is taken.
    pub fn create(&self, id: Option<&str>, meta: &Meta) -> Result<Writer, HistoryError> {
        let now = self.now();
        let id = id.map_or_else(|| new_id(now), str::to_owned);
        let path = self.path(&id)?;
        let lock = self.lock(&id)?;
        Writer::create(path, lock, &id, meta, self.clock.clone())
    }

    /// Adds a whole conversation in one step, so that nothing half taken in is ever in the list. Gives its new id.
    pub(super) fn add(&self, at: Ms, meta: Meta, messages: &[Line]) -> Result<String, HistoryError> {
        let id = new_id(self.now());
        let begin = [Line::Head { v: VERSION, id: id.clone(), at }, Line::Meta(meta)];
        let mut raw = Vec::new();
        for line in begin.iter().chain(messages) {
            raw.extend(write(line)?);
            if raw.len() as u64 > LARGEST_FILE {
                return Err(HistoryError::TooLarge);
            }
        }
        write_private(&self.path(&id)?, &raw)?;
        Ok(id)
    }

    /// Opens a conversation for writing. While the writer lives, no other program can write in it.
    ///
    /// # Errors
    /// [`HistoryError::Busy`], [`HistoryError::ReadOnly`], [`HistoryError::Missing`]
    pub fn write(&self, id: &str) -> Result<Writer, HistoryError> {
        let path = self.path(id)?;
        if !path.exists() {
            return Err(HistoryError::Missing(id.to_owned()));
        }
        let lock = self.lock(id)?;
        Writer::open(path, lock, id, self.clock.clone())
    }

    /// Reads a conversation. It needs no lock: a line that is being written is not whole yet and is left out.
    ///
    /// # Errors
    /// [`HistoryError::Missing`], [`HistoryError::TooLarge`]
    pub fn read(&self, id: &str) -> Result<Conversation, HistoryError> {
        let raw = read_file(&self.path(id)?, id)?;
        Ok(Conversation::build(id, &parse(&raw, false)))
    }

    /// Whether a program is writing in it at this moment.
    pub fn is_busy(&self, id: &str) -> bool {
        is_id(id) && matches!(Lock::try_take(&self.lock_path(id)), Ok(None))
    }

    /// All conversations, pinned ones first, then the newest. A file that cannot be read is left out.
    ///
    /// # Errors
    /// The folder cannot be read.
    pub fn list(&self) -> Result<Vec<Head>, HistoryError> {
        let files = self.files()?;
        let mut heads = in_parts(&files, |part| part.iter().filter_map(|(id, path, _)| head(id, path)).collect());
        heads.sort_by(|a, b| {
            (b.meta.pinned, b.changed_at).cmp(&(a.meta.pinned, a.changed_at)).then_with(|| b.id.cmp(&a.id))
        });
        Ok(heads)
    }

    /// Finds a conversation by the beginning of its id. An empty text means the newest one.
    ///
    /// # Errors
    /// [`HistoryError::Missing`], [`HistoryError::Ambiguous`]
    pub fn find(&self, start: &str) -> Result<String, HistoryError> {
        let missing = || HistoryError::Missing(crate::text::short_line(start, 80));
        if start.is_empty() {
            let newest = self.list()?.into_iter().filter(|h| h.questions > 0).max_by_key(|h| h.changed_at);
            return newest.map(|h| h.id).ok_or_else(|| HistoryError::Missing("yet".to_owned()));
        }
        let ids: Vec<String> = self.files()?.into_iter().map(|(id, ..)| id).collect();
        if ids.iter().any(|id| id == start) {
            return Ok(start.to_owned());
        }
        let mut fitting = ids.into_iter().filter(|id| id.starts_with(start));
        let first = fitting.next().ok_or_else(missing)?;
        if fitting.next().is_some() { Err(HistoryError::Ambiguous(start.to_owned())) } else { Ok(first) }
    }

    /// Id, path and time of every file, the newest first.
    pub(super) fn files(&self) -> Result<Vec<(String, PathBuf, SystemTime)>, HistoryError> {
        let folder = match fs::read_dir(self.conversations()) {
            Ok(folder) => folder,
            Err(error) if matches!(error.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => {
                return Ok(Vec::new());
            }
            Err(error) => return Err(error.into()),
        };
        let mut files = Vec::new();
        for entry in folder.take(MOST_FILES).flatten() {
            let path = entry.path();
            let id = path.file_stem().and_then(|s| s.to_str()).filter(|id| is_id(id)).map(str::to_owned);
            let ours = path.extension().is_some_and(|e| e == "jsonl");
            if let (true, Some(id), Ok(meta)) = (ours, id, entry.metadata())
                && meta.is_file()
            {
                files.push((id, path, meta.modified().unwrap_or(SystemTime::UNIX_EPOCH)));
            }
        }
        files.sort_unstable_by(|a, b| b.2.cmp(&a.2).then_with(|| b.0.cmp(&a.0)));
        Ok(files)
    }

    /// Removes a conversation now and for good, and the copies of files that only it used.
    ///
    /// # Errors
    /// [`HistoryError::Busy`] while an answer is written in it.
    pub fn delete(&self, id: &str) -> Result<(), HistoryError> {
        let path = self.path(id)?;
        let lock = self.lock(id)?;
        let own = match read_file(&path, id) {
            Ok(raw) => files_in(&raw),
            Err(HistoryError::TooLarge) => HashSet::new(),
            Err(error) => return Err(error),
        };
        fs::remove_file(&path)?;
        // On Windows an open file cannot be removed, so an empty lock may stay there.
        let _ = fs::remove_file(self.lock_path(id));
        drop(lock);
        self.sweep(&own);
        Ok(())
    }

    /// Removes every conversation that nobody is writing in. Gives the number of those that stayed.
    ///
    /// # Errors
    /// The folder cannot be read.
    pub fn delete_all(&self) -> Result<usize, HistoryError> {
        let mut stayed = 0;
        for (id, path, _) in self.files()? {
            match self.lock(&id) {
                Ok(_lock) => {
                    if fs::remove_file(&path).is_err() {
                        stayed += 1;
                    }
                    let _ = fs::remove_file(self.lock_path(&id));
                }
                Err(_) => stayed += 1,
            }
        }
        let every = fs::read_dir(self.folder.join("files")).into_iter().flatten().flatten();
        self.sweep(&every.map(|e| e.file_name().to_string_lossy().into_owned()).collect());
        Ok(stayed)
    }

    fn sweep(&self, sure: &HashSet<String>) {
        let Some(mut used) = self.named_elsewhere() else { return };
        let Ok(files) = self.files() else { return };
        for (id, path, _) in files {
            match read_file(&path, &id) {
                Ok(raw) => used.extend(files_in(&raw)),
                // It may use any file: better keep them all.
                Err(HistoryError::Missing(_)) => {}
                Err(_) => return,
            }
        }
        self.blobs().sweep(&used, sure, self.now());
    }

    /// Checksums that stand in the lists of the desktop app: presets and drafts have files too. `None`: a list is there
    /// and cannot be read, so nobody knows what it needs.
    fn named_elsewhere(&self) -> Option<HashSet<String>> {
        let mut found = HashSet::new();
        for list in LISTS {
            let raw = read_at_most(&self.folder.join(list), LARGEST_FILE).ok()?.unwrap_or_default();
            let words = raw.split(|b| !b.is_ascii_hexdigit()).filter(|word| word.len() == 64);
            found.extend(words.map(|word| String::from_utf8_lossy(word).into_owned()));
        }
        Some(found)
    }

    fn blobs(&self) -> Blobs {
        Blobs(self.folder.join("files"))
    }

    /// Copies a file into the folder, so that the question can be sent again later.
    ///
    /// # Errors
    /// The folder cannot be written.
    pub fn keep_file(&self, file: &Attachment) -> Result<FileRef, HistoryError> {
        self.blobs().keep(file, self.now())
    }

    /// The content of a file that was kept. `None`: it is gone or was changed.
    pub fn load_file(&self, file: &FileRef) -> Option<Attachment> {
        self.blobs().load(file)
    }

    /// What a model is told to go on after `last`, or after the newest message. Files that are gone are named, so that the
    /// customer hears about it before the question is sent.
    pub fn turns(&self, conversation: &Conversation, last: Option<&str>) -> (Vec<Turn>, Vec<String>) {
        let mut gone = Vec::new();
        let turns = conversation.branch(last).into_iter().map(|message| match &message.said {
            Said::Answer { .. } => Turn::assistant(message.text.clone()),
            Said::Question { files } => {
                let mut found = Vec::new();
                for file in files {
                    match self.load_file(file) {
                        Some(content) => found.push(content),
                        None => gone.push(file.name.clone()),
                    }
                }
                Turn::user(message.text.clone()).with(found)
            }
        });
        let turns = turns.collect();
        (turns, gone)
    }
}

fn head(id: &str, path: &Path) -> Option<Head> {
    let raw = read_file(path, id).ok()?;
    let all = Conversation::build(id, &parse(&raw, true));
    Some(Head {
        id: id.to_owned(),
        changed_at: all.changed_at(),
        cost: all.cost(),
        questions: all.messages.iter().filter(|m| !m.is_answer()).count(),
        open: all.open_answers().iter().any(|answer| answer.unfinished || answer.request.is_some()),
        read_only: all.read_only,
        meta: all.meta,
    })
}

/// Below this many files one thread is as fast.
const FEW: usize = 64;

/// Works on parts of a list with up to four threads and puts the results together in the old order.
pub(super) fn in_parts<T: Sync, R: Send>(all: &[T], work: impl Fn(&[T]) -> Vec<R> + Sync) -> Vec<R> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
    if all.len() < FEW || threads == 1 {
        return work(all);
    }
    std::thread::scope(|scope| {
        let parts = all.chunks(all.len().div_ceil(threads));
        let running: Vec<_> = parts.map(|part| scope.spawn(|| work(part))).collect();
        // A thread that failed leaves its part out, as a file that cannot be read is left out.
        running.into_iter().filter_map(|thread| thread.join().ok()).flatten().collect()
    })
}

/// The checksums of all files in a conversation.
fn files_in(raw: &[u8]) -> HashSet<String> {
    let mut found = HashSet::new();
    for (_, line) in parse(raw, true).lines {
        if let Some(Line::User { files, .. }) = line {
            found.extend(files.into_iter().map(|f| f.sha256));
        }
    }
    found
}

pub(super) fn read_file(path: &Path, id: &str) -> Result<Vec<u8>, HistoryError> {
    match read_at_most(path, LARGEST_FILE) {
        Ok(Some(raw)) => Ok(raw),
        Ok(None) => Err(HistoryError::Missing(id.to_owned())),
        Err(error) if error.kind() == std::io::ErrorKind::InvalidData => Err(HistoryError::TooLarge),
        Err(error) => Err(error.into()),
    }
}

/// `20261223-k3f9qz`: sorts by day, short enough to type, and all in small letters, because some systems do not tell
/// large ones apart in file names.
fn new_id(now: Ms) -> String {
    let date: String = now.rfc3339().chars().filter(char::is_ascii_digit).take(8).collect();
    format!("{date}-{}", random_base62(8).to_ascii_lowercase())
}
