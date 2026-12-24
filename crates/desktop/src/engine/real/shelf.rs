//! Everything on this computer's disk: the conversations, which the command line shares, and the settings, presets and
//! drafts of the app. All of it blocks, so it runs beside the async tasks.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, SystemTime};

use blance_client::ask::{Question, Turn};
use blance_client::attach::{AttachError, Attachment};
use blance_client::config::Config;
use blance_client::files::{read_at_most, write_private};
use blance_client::history::{self, End, History, HistoryError, OpenAnswer, Writer, export_all, stop};
use blance_client::places::{Places, Vars};
use blance_common::{Id, Req, SharedClock, Zone};
use blance_money::Micros;
use blance_shapes::ModelCard;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::engine::{Ask, Meta, NewQuestion, Start};
use crate::model::{
    Answer, Conversation, ConversationId, Draft, End as Ending, Export, Failure, FileRef, FileTrouble, Found, Lang,
    MAX_FILE, Message, MessageId, Place, Preset, Receipt, Refusal, Said, Settings, Words,
};

/// Settings, presets and drafts are small. A larger file is not ours.
const LARGEST: u64 = 16 * 1024 * 1024;
/// How long a conversation is waited for that another program is writing in.
const PATIENCE: Duration = Duration::from_secs(3);
const SHORT: Duration = Duration::from_millis(100);
/// Hits of a search that are looked at, and conversations that are shown.
const MOST_HITS: usize = 400;
const MOST_FOUND: usize = 40;

/// A writer that several tasks of this app share. It holds the lock of the conversation while anybody has it.
pub(super) type Shared = Arc<Mutex<Writer>>;

/// A panic in one task must not take the conversations from all others.
pub(super) fn lock<T: ?Sized>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What this app knows of a message that could not be written: where it stands, and the question itself.
struct Unwritten {
    parent: Option<MessageId>,
    question: Option<NewQuestion>,
}

/// The disk.
pub(super) struct Shelf {
    places: Places,
    vars: Vars,
    clock: SharedClock,
    history: Mutex<History>,
    /// Conversations that somebody in this app is writing in.
    open: Mutex<HashMap<String, Weak<Mutex<Writer>>>>,
    /// Heads that still have to be written, because another program had the conversation.
    metas: Mutex<HashMap<ConversationId, Meta>>,
    unwritten: Mutex<HashMap<MessageId, Unwritten>>,
    /// When each conversation was changed last, as far as this app knows.
    stamps: Mutex<HashMap<String, SystemTime>>,
    settings: Mutex<Settings>,
    presets: Mutex<Vec<Preset>>,
    drafts: Mutex<BTreeMap<Place, Draft>>,
    heads_pen: Mutex<()>,
    /// Only one of the lists is written at a time, and always as it is at that moment.
    pen: Mutex<()>,
}

/// What an answer costs, or cost, for the end of its line in the history.
#[derive(Clone, Copy, Debug)]
pub(super) struct Settled {
    pub cost: Micros,
    pub input: u64,
    pub output: u64,
    pub millis: Option<i64>,
}

impl Shelf {
    /// Reads the settings and finds the folder of the conversations. Gives also what is wrong with a file.
    pub fn open(places: Places, vars: Vars, clock: SharedClock) -> (Self, Vec<String>) {
        let mut trouble = Vec::new();
        let own_folder = match Config::open(&places, &vars) {
            Ok(config) => config.settings.history_folder,
            Err(error) => {
                trouble.push(error.to_string());
                None
            }
        };
        let history = History::new(&places, own_folder.as_deref(), clock.clone());
        let path = settings_file(&places);
        let mut settings: Settings = match read_text(&path).map(|text| toml::from_str(&text)) {
            None => Settings { language: language(&vars), ..Settings::default() },
            Some(Ok(settings)) => settings,
            Some(Err(_)) => {
                trouble.push(set_aside(&places, &path));
                Settings::default()
            }
        };
        // One folder for both programs, so one place that says where it is.
        settings.history = own_folder;
        let shelf = Self {
            places,
            vars,
            clock,
            history: Mutex::new(history),
            open: Mutex::default(),
            metas: Mutex::default(),
            unwritten: Mutex::default(),
            stamps: Mutex::default(),
            settings: Mutex::new(settings),
            presets: Mutex::default(),
            drafts: Mutex::default(),
            heads_pen: Mutex::default(),
            pen: Mutex::default(),
        };
        shelf.read_lists(&mut trouble);
        (shelf, trouble)
    }

    fn read_lists(&self, trouble: &mut Vec<String>) {
        *lock(&self.presets) = self.list(history::LISTS[0], trouble);
        let drafts: Vec<(Place, Draft)> = self.list(history::LISTS[1], trouble);
        *lock(&self.drafts) = drafts.into_iter().collect();
    }

    fn list<T: DeserializeOwned + Default>(&self, name: &str, trouble: &mut Vec<String>) -> T {
        let path = self.history().folder().join(name);
        let Some(text) = read_text(&path) else { return T::default() };
        serde_json::from_str(&text).unwrap_or_else(|_| {
            trouble.push(set_aside(&self.places, &path));
            T::default()
        })
    }

    pub fn history(&self) -> History {
        lock(&self.history).clone()
    }

    pub fn words(&self) -> Words {
        Words(lock(&self.settings).language)
    }

    /// The key that the settings name.
    pub fn settings(&self) -> Settings {
        lock(&self.settings).clone()
    }

    /// Everything the window needs first. Answers that were cut off come with their conversation, so that the window
    /// asks what they cost.
    pub fn start(&self) -> (Start, Vec<String>) {
        let mut trouble = Vec::new();
        let history = self.history();
        let heads = history.list().unwrap_or_else(|error| {
            trouble.push(error.to_string());
            Vec::new()
        });
        self.remember_stamps();
        let conversations = heads
            .into_iter()
            .map(|head| {
                let open = head.open && head.read_only.is_none() && !history.is_busy(&head.id);
                let mut conversation = window_head(&head);
                if open && let Ok(all) = history.read(&head.id) {
                    conversation.load(messages(&all, self.words()));
                }
                conversation
            })
            .collect();
        let start = Start {
            settings: self.settings(),
            presets: lock(&self.presets).clone(),
            conversations,
            drafts: lock(&self.drafts).clone().into_iter().collect(),
            folder: self.folder(),
            crash: None,
        };
        (start, trouble)
    }

    /// The folder as people read it, and how much is in it.
    pub fn folder(&self) -> (String, u64) {
        let folder = self.history().folder().to_owned();
        let sizes = ["conversations", "files"].map(|part| {
            let files = std::fs::read_dir(folder.join(part)).into_iter().flatten().flatten();
            files.filter_map(|file| file.metadata().ok()).map(|meta| meta.len()).sum::<u64>()
        });
        (self.places.short(&folder), sizes.iter().sum())
    }

    // --- conversations -------------------------------------------------------------------------------------------

    /// Opens a conversation for writing, or joins the task that has it open.
    fn writer(&self, id: &str) -> Result<Shared, HistoryError> {
        let mut open = lock(&self.open);
        open.retain(|_, writer| writer.strong_count() > 0);
        if let Some(writer) = open.get(id).and_then(Weak::upgrade) {
            return Ok(writer);
        }
        let writer = Arc::new(Mutex::new(self.history().write(id)?));
        open.insert(id.to_owned(), Arc::downgrade(&writer));
        Ok(writer)
    }

    /// The same, with some patience for another program.
    fn writer_soon(&self, id: &str) -> Result<Shared, HistoryError> {
        let end = std::time::Instant::now() + PATIENCE;
        loop {
            match self.writer(id) {
                Err(HistoryError::Busy) if std::time::Instant::now() < end => std::thread::sleep(SHORT),
                other => return other,
            }
        }
    }

    /// Writes question and answer down before the request leaves. The writer keeps other programs away until the answer
    /// has ended.
    pub fn begin(&self, ask: &Ask) -> Result<Shared, HistoryError> {
        let written = self.try_to_begin(ask);
        if written.is_err() {
            // The next question must still find its place, and the same one can be asked again.
            let mut unwritten = lock(&self.unwritten);
            if let Some(new) = &ask.question {
                let question = Unwritten { parent: new.parent.clone(), question: Some(new.clone()) };
                unwritten.insert(new.id.clone(), question);
            }
            unwritten.insert(ask.answer.clone(), Unwritten { parent: Some(ask.parent.clone()), question: None });
        }
        written
    }

    fn try_to_begin(&self, ask: &Ask) -> Result<Shared, HistoryError> {
        let id = ask.meta.conversation.as_str();
        let writer = match self.writer_soon(id) {
            // The first question, or somebody has deleted the conversation meanwhile.
            Err(HistoryError::Missing(_)) => {
                let writer = Arc::new(Mutex::new(self.history().create(Some(id), &head_line(&ask.meta))?));
                lock(&self.open).insert(id.to_owned(), Arc::downgrade(&writer));
                writer
            }
            other => other?,
        };
        {
            let mut writer = lock(&writer);
            writer.set_meta(&head_line(&ask.meta))?;
            let known = |id: &MessageId| writer.conversation().message(id.as_str()).is_some();
            let new = match &ask.question {
                Some(new) => Some(new.clone()),
                None if known(&ask.parent) => None,
                None => lock(&self.unwritten).get(&ask.parent).and_then(|u| u.question.clone()),
            };
            let what = match new {
                Some(new) => {
                    let unwritten = lock(&self.unwritten);
                    let mut parent = new.parent;
                    while let Some(id) = parent.take_if(|id| !known(id)) {
                        parent = unwritten.get(&id).and_then(|u| u.parent.clone());
                    }
                    history::Ask::Question(history::NewQuestion {
                        id: Some(new.id.as_str().to_owned()),
                        parent: parent.map(|id| id.as_str().to_owned()),
                        text: new.text.to_string(),
                        files: new.files.iter().map(file_line).collect(),
                    })
                }
                None => history::Ask::Again(ask.parent.as_str().to_owned()),
            };
            writer.begin(what, Some(ask.answer.as_str()), &ask.meta.model)?;
        }
        lock(&self.unwritten).remove(&ask.parent);
        self.wrote(id);
        Ok(writer)
    }

    /// Writes the end of an answer. Other programs may have the conversation again afterwards.
    pub fn end(&self, writer: Shared, answer: &MessageId, text: &str, end: &End) -> Result<(), HistoryError> {
        let id = lock(&writer).conversation().id.clone();
        let written = lock(&writer).done(answer.as_str(), text, end);
        // While the writer is there, nobody takes this for the work of another program.
        self.wrote(&id);
        written
    }

    /// Notes a head that has to be written: [`Shelf::write_heads`].
    pub fn note_head(&self, meta: Meta) {
        lock(&self.metas).insert(meta.conversation.clone(), meta);
    }

    /// The next question brings a newer head.
    pub fn forget_head(&self, id: &ConversationId) {
        lock(&self.metas).remove(id);
    }

    /// Writes the heads that can be written now. `true`: some are still waiting for another program.
    pub fn write_heads(&self) -> bool {
        let _pen = lock(&self.heads_pen);
        let waiting = std::mem::take(&mut *lock(&self.metas));
        for (id, meta) in waiting {
            let written = self.writer(id.as_str()).and_then(|writer| {
                let written = lock(&writer).set_meta(&head_line(&meta));
                self.wrote(id.as_str());
                written
            });
            if let Err(HistoryError::Busy) = written {
                // A newer one may have come meanwhile: that one counts.
                lock(&self.metas).entry(id).or_insert(meta);
            }
        }
        !lock(&self.metas).is_empty()
    }

    /// The messages of a conversation, and whether it can only be read.
    pub fn load(&self, id: &ConversationId) -> Result<(Vec<Message>, bool), HistoryError> {
        let all = self.history().read(id.as_str())?;
        Ok((messages(&all, self.words()), all.read_only.is_some()))
    }

    /// An answer whose cost is not in the history.
    pub fn open_answer(&self, id: &ConversationId, answer: &MessageId) -> Option<OpenAnswer> {
        let all = self.history().read(id.as_str()).ok()?;
        all.open_answers().into_iter().find(|open| open.id == answer.as_str())
    }

    /// Writes down what an answer cost, once the server has said it.
    pub fn settle(&self, id: &ConversationId, answer: &MessageId, cost: Option<Settled>) -> Result<(), HistoryError> {
        let writer = self.writer_soon(id.as_str())?;
        let known = lock(&writer).conversation().message(answer.as_str()).and_then(|m| m.end().cloned());
        let old = known.unwrap_or(End {
            stop: stop::CUT_OFF.to_owned(),
            input_tokens: 0,
            output_tokens: 0,
            cost: None,
            millis: None,
        });
        let new = match cost {
            Some(cost) => End {
                cost: Some(cost.cost),
                input_tokens: cost.input,
                output_tokens: cost.output,
                millis: old.millis.or(cost.millis),
                ..old
            },
            None => old,
        };
        let written = lock(&writer).settle(answer.as_str(), &new);
        self.wrote(id.as_str());
        written
    }

    /// The question as a model reads it.
    pub fn question(&self, ask: &Ask, card: Option<&ModelCard>) -> Result<Question, String> {
        let history = self.history();
        let mut turns = Vec::with_capacity(ask.parts.len() * 2);
        for part in &ask.parts {
            let files = part.files.iter().map(|file| {
                history.load_file(&file_line(file)).ok_or_else(|| {
                    self.words().say(
                        format!("The file {} is no longer in the folder of the app. Attach it again.", file.name),
                        format!("File {} sudah tidak ada di folder aplikasi. Lampirkan lagi.", file.name),
                    )
                })
            });
            turns.push(Turn::user(&*part.question).with(files.collect::<Result<_, _>>()?));
            turns.extend(part.answer.as_deref().map(Turn::assistant));
        }
        let most = card.map_or(u64::MAX, |card| card.max_output_tokens);
        Ok(Question {
            model: ask.meta.model.clone(),
            system: ask.instructions.clone(),
            turns,
            longest: ask.longest.unwrap_or_else(|| blance_client::ask::usual_longest(most)).min(most),
        })
    }

    /// Conversations with these words in their texts. Titles are searched by the window itself.
    pub fn search(&self, words: &str) -> Result<Vec<Found>, HistoryError> {
        let mut found: Vec<Found> = Vec::new();
        for hit in self.history().search(words, MOST_HITS)? {
            let last = found.last().map(|f| f.conversation.as_str());
            if hit.message.is_some() && last != Some(&hit.conversation) && found.len() < MOST_FOUND {
                found.push(Found { conversation: ConversationId::new(hit.conversation), snippet: hit.around });
            }
        }
        Ok(found)
    }

    /// Copies a file into the folder of the conversations.
    pub fn attach(&self, file: Result<Attachment, AttachError>, name: &str) -> Result<FileRef, FileTrouble> {
        let file = file.map_err(|error| match error {
            AttachError::NotSupported(name) | AttachError::Empty(name) | AttachError::NotAFile(name) => {
                FileTrouble::Kind(name)
            }
            AttachError::TooLarge { name, .. } => FileTrouble::TooLarge(name),
            AttachError::TooMany(_) => FileTrouble::TooMuch,
            AttachError::Missing(name) | AttachError::Forbidden(name) | AttachError::Unreadable(name) => {
                FileTrouble::Unreadable(name)
            }
        })?;
        if file.bytes.len() as u64 > MAX_FILE {
            return Err(FileTrouble::TooLarge(name.to_owned()));
        }
        let kept = self.history().keep_file(&file).map_err(|_| FileTrouble::Unreadable(name.to_owned()))?;
        Ok(window_file(&kept))
    }

    /// Writes one conversation or all of them to a file of the customer.
    pub fn export(
        &self,
        id: Option<&ConversationId>,
        format: Export,
        zone: &Zone,
        to: &Path,
    ) -> Result<String, HistoryError> {
        let history = self.history();
        match (id, format) {
            (Some(id), Export::Markdown) => {
                write_private(to, history::to_markdown(&history.read(id.as_str())?, zone).as_bytes())?;
            }
            (Some(id), Export::Json) => {
                write_private(to, history::to_json(&history.read(id.as_str())?).as_bytes())?;
            }
            (_, Export::Zip) | (None, _) => {
                // Half an archive must not look like a whole one.
                let part = to.with_extension("part");
                let written = std::fs::File::create(&part)
                    .map_err(HistoryError::from)
                    .and_then(|file| export_all(&history, zone, file))
                    .and_then(|_| Ok(std::fs::rename(&part, to)?));
                if written.is_err() {
                    let _ = std::fs::remove_file(&part);
                }
                written?;
            }
        }
        Ok(self.places.short(to))
    }

    /// Waits until nobody in this app writes in a conversation (`None`: in any).
    fn wait_until_closed(&self, id: Option<&str>) {
        let end = std::time::Instant::now() + PATIENCE;
        while std::time::Instant::now() < end {
            let busy = |(open, writer): (&String, &Weak<Mutex<Writer>>)| {
                id.is_none_or(|id| id == open) && writer.strong_count() > 0
            };
            if !lock(&self.open).iter().any(busy) {
                return;
            }
            std::thread::sleep(SHORT / 4);
        }
    }

    /// Removes a conversation and its draft.
    pub fn delete(&self, id: &ConversationId) -> Result<(), HistoryError> {
        lock(&self.metas).remove(id);
        if lock(&self.drafts).remove(&Place::Conversation(id.clone())).is_some() {
            self.write_drafts()?;
        }
        self.wait_until_closed(Some(id.as_str()));
        let deleted = self.history().delete(id.as_str());
        // One that stayed is found again at the next look, and comes back into the list.
        lock(&self.stamps).remove(id.as_str());
        match deleted {
            // It never had a question, or somebody else was faster.
            Err(HistoryError::Missing(_)) => Ok(()),
            other => other,
        }
    }

    /// Removes all conversations and drafts. Gives the number of those that another program is writing in.
    pub fn delete_all(&self) -> Result<usize, HistoryError> {
        lock(&self.metas).clear();
        lock(&self.drafts).clear();
        self.write_drafts()?;
        self.wait_until_closed(None);
        let stayed = self.history().delete_all();
        lock(&self.stamps).clear();
        stayed
    }

    // --- what other programs write -------------------------------------------------------------------------------

    /// Remembers that this app was the last to write in a conversation.
    fn wrote(&self, id: &str) {
        let path = self.history().folder().join("conversations").join(format!("{id}.jsonl"));
        let modified = std::fs::metadata(path).and_then(|meta| meta.modified());
        let mut stamps = lock(&self.stamps);
        match modified {
            Ok(at) => stamps.insert(id.to_owned(), at),
            Err(_) => stamps.remove(id),
        };
    }

    fn remember_stamps(&self) {
        if let Ok(stamps) = self.history().stamps() {
            *lock(&self.stamps) = stamps.into_iter().collect();
        }
    }

    /// What another program has made, changed and deleted since the last look.
    pub fn look_around(&self) -> (Vec<Conversation>, Vec<ConversationId>) {
        let history = self.history();
        let Ok(now) = history.stamps() else { return Default::default() };
        let now: HashMap<String, SystemTime> = now.into_iter().collect();
        let ours = |id: &String| lock(&self.open).get(id).is_some_and(|writer| writer.strong_count() > 0);
        let (mut changed, mut gone) = (Vec::new(), Vec::new());
        {
            let mut known = lock(&self.stamps);
            changed.extend(now.iter().filter(|(id, at)| known.get(*id) != Some(at)).map(|(id, _)| id.clone()));
            gone.extend(known.keys().filter(|id| !now.contains_key(*id)).cloned());
            changed.retain(|id| !ours(id));
            gone.retain(|id| !ours(id));
            for id in &changed {
                if let Some(at) = now.get(id) {
                    known.insert(id.clone(), *at);
                }
            }
            known.retain(|id, _| !gone.contains(id));
        }
        let heads = changed.iter().filter_map(|id| history.read(id).ok()).map(|all| window_head(&head_of(&all)));
        (heads.collect(), gone.into_iter().map(ConversationId::new).collect())
    }

    // --- settings, presets, drafts --------------------------------------------------------------------------------

    /// Notes new settings. `Some`: the conversations have to move there, see [`Shelf::move_to`].
    pub fn note_settings(&self, new: Settings) -> Option<PathBuf> {
        let mut old = lock(&self.settings);
        let moves = new.history.clone().filter(|folder| old.history.as_ref() != Some(folder));
        *old = new;
        moves
    }

    pub fn write_settings(&self) -> Result<(), HistoryError> {
        let _pen = lock(&self.pen);
        // The folder stands in the settings of the command line, which looks for it there.
        let settings = Settings { history: None, ..self.settings() };
        let text = toml::to_string_pretty(&settings).map_err(|error| HistoryError::Files(error.to_string()))?;
        Ok(write_private(&settings_file(&self.places), text.as_bytes())?)
    }

    /// Takes the conversations to another folder, for both programs.
    pub fn move_to(&self, wished: &Path) -> Result<(), String> {
        let as_text = |error: HistoryError| match error {
            HistoryError::Busy => self
                .words()
                .t(
                    "An answer is being written. Move the folder when it is finished.",
                    "Sebuah jawaban sedang ditulis. Pindahkan folder setelah selesai.",
                )
                .to_owned(),
            other => other.to_string(),
        };
        self.wait_until_closed(None);
        let _pen = lock(&self.pen);
        // Between the documents of the customer our files get a folder of their own.
        let is_empty = std::fs::read_dir(wished).map_or(true, |mut inside| inside.next().is_none());
        let is_ours = History::new(&self.places, Some(wished), self.clock.clone()).is_in_use();
        let folder = if is_empty || is_ours { wished.to_owned() } else { wished.join("BlanceAI") };
        // No task may open a conversation until everything has arrived.
        let open = lock(&self.open);
        if open.values().any(|writer| writer.strong_count() > 0) {
            return Err(as_text(HistoryError::Busy));
        }
        let mut history = lock(&self.history);
        let mut config = Config::open(&self.places, &self.vars).map_err(|error| error.to_string())?;
        let before = config.settings.history_folder.clone().unwrap_or_default();
        config.set("history_folder", &folder.to_string_lossy()).map_err(|error| error.to_string())?;
        *history = history.move_to(&folder).map_err(|error| {
            // Everything is still in the old folder, and there both programs must go on looking.
            let _ = config.set("history_folder", &before.to_string_lossy());
            as_text(error)
        })?;
        Ok(())
    }

    pub fn note_presets(&self, presets: Vec<Preset>) {
        *lock(&self.presets) = presets;
    }

    pub fn write_presets(&self) -> Result<(), HistoryError> {
        self.write_list(history::LISTS[0], || lock(&self.presets).clone())
    }

    /// Notes a draft, or forgets it when it is empty.
    pub fn note_draft(&self, place: Place, draft: Draft) {
        let mut drafts = lock(&self.drafts);
        if draft.is_empty() {
            drafts.remove(&place)
        } else {
            drafts.insert(place, draft)
        };
    }

    pub fn write_drafts(&self) -> Result<(), HistoryError> {
        self.write_list(history::LISTS[1], || lock(&self.drafts).clone().into_iter().collect::<Vec<_>>())
    }

    fn write_list<T: Serialize>(&self, name: &str, now: impl FnOnce() -> T) -> Result<(), HistoryError> {
        let _pen = lock(&self.pen);
        let raw = serde_json::to_vec_pretty(&now()).map_err(std::io::Error::from)?;
        Ok(write_private(&self.history().folder().join(name), &raw)?)
    }
}

fn settings_file(places: &Places) -> PathBuf {
    places.config.join("desktop.toml")
}

fn read_text(path: &Path) -> Option<String> {
    let raw = read_at_most(path, LARGEST).ok()??;
    Some(String::from_utf8_lossy(&raw).into_owned())
}

/// A file that cannot be read is kept under another name, because the next change would write over it.
fn set_aside(places: &Places, path: &Path) -> String {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(".damaged");
    let aside = path.with_file_name(name);
    let _ = std::fs::rename(path, &aside);
    format!("{} is damaged and was set aside as {}.", places.short(path), places.short(&aside))
}

fn head_line(meta: &Meta) -> history::Meta {
    history::Meta {
        title: meta.title.clone(),
        model: meta.model.clone(),
        pinned: meta.pinned,
        archived: meta.archived,
        preset: meta.preset.as_ref().map(|preset| preset.as_str().to_owned()),
    }
}

fn head_of(all: &history::Conversation) -> history::Head {
    history::Head {
        id: all.id.clone(),
        meta: all.meta.clone(),
        changed_at: all.changed_at(),
        cost: all.cost(),
        questions: 0,
        open: false,
        read_only: all.read_only,
    }
}

fn window_head(head: &history::Head) -> Conversation {
    let id = ConversationId::new(head.id.as_str());
    let mut out = Conversation::new(id, head.meta.title.clone(), head.meta.model.clone(), head.changed_at);
    out.preset = head.meta.preset.as_deref().map(crate::model::PresetId::new);
    (out.pinned, out.archived) = (head.meta.pinned, head.meta.archived);
    (out.cost, out.read_only) = (head.cost, head.read_only.is_some());
    out.unload();
    out
}

fn file_line(file: &FileRef) -> history::FileRef {
    let FileRef { name, sha256, bytes, mime } = file.clone();
    history::FileRef { name, sha256, bytes, mime }
}

fn window_file(file: &history::FileRef) -> FileRef {
    let history::FileRef { name, sha256, bytes, mime } = file.clone();
    FileRef { name, sha256, bytes, mime }
}

/// The messages as the window shows them.
fn messages(all: &history::Conversation, words: Words) -> Vec<Message> {
    let said = |message: &history::Message| match &message.said {
        history::Said::Question { files } => {
            Said::Question { text: message.text.as_str().into(), files: files.iter().map(window_file).collect() }
        }
        history::Said::Answer { model, request, end } => {
            Said::Answer(answer(model, &message.text, *request, end.as_ref(), words))
        }
    };
    all.messages
        .iter()
        .map(|message| Message {
            id: MessageId::new(message.id.as_str()),
            parent: message.parent.as_deref().map(MessageId::new),
            at: message.at,
            said: said(message),
        })
        .collect()
}

fn answer(model: &str, text: &str, request: Option<Id<Req>>, end: Option<&End>, words: Words) -> Answer {
    let ending = match end.map(|end| end.stop.as_str()) {
        None | Some(stop::CUT_OFF) => Ending::CutOff,
        Some(stop::STOPPED) => Ending::Stopped,
        Some(stop::BROKEN) => Ending::Broken,
        // Why it was is not in the file. What counts is that it can be asked again and cost nothing.
        Some(stop::REFUSED) => Ending::Refused(Refusal::Other(
            words
                .t("This was not sent, so nothing was charged.", "Ini tidak terkirim, jadi tidak ada biaya.")
                .to_owned(),
        )),
        Some(stop::FAILED) => {
            Ending::Failed(Failure::Other(words.t("There was no answer.", "Tidak ada jawaban.").to_owned()))
        }
        Some("max_tokens" | "model_context_window_exceeded") => Ending::Length,
        Some(_) => Ending::Finished,
    };
    let receipt = Receipt {
        request: request.map(|id| id.to_string()).unwrap_or_default(),
        cost: end.and_then(|end| end.cost),
        input: end.map_or(0, |end| end.input_tokens),
        output: end.map_or(0, |end| end.output_tokens),
        millis: end.and_then(|end| end.millis).unwrap_or(0),
    };
    Answer::from_history(model, text, ending, Some(receipt))
}

/// The language of a new customer: that of the computer, when it is one of ours.
fn language(vars: &Vars) -> Lang {
    let of = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|name| vars.get(name)).unwrap_or_default();
    if of.starts_with("id") { Lang::Id } else { Lang::En }
}

#[cfg(test)]
mod tests {
    use blance_client::places::System;
    use blance_common::SystemClock;

    use super::*;

    fn open(home: &Path, lang: &str) -> (Shelf, Vec<String>) {
        let vars = Vars::from_pairs([("HOME", home.to_str().unwrap()), ("LANG", lang)]);
        Shelf::open(Places::find(&vars, System::Linux).unwrap(), vars, Arc::new(SystemClock))
    }

    #[test]
    fn the_first_start_speaks_the_language_of_the_computer() {
        let home = tempfile::tempdir().unwrap();
        for (lang, ours) in [("id_ID.UTF-8", Lang::Id), ("de_DE.UTF-8", Lang::En), ("", Lang::En)] {
            let (shelf, trouble) = open(home.path(), lang);
            assert_eq!((shelf.settings().language, trouble.len()), (ours, 0), "{lang}");
        }
    }

    #[test]
    fn a_damaged_file_is_set_aside_and_not_written_over() {
        let home = tempfile::tempdir().unwrap();
        let (config, data) = (home.path().join(".config/blance"), home.path().join(".local/share/blance"));
        std::fs::create_dir_all(&config).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(config.join("desktop.toml"), "text_size = \"large").unwrap();
        std::fs::write(data.join("presets.json"), "[{").unwrap();
        let (shelf, trouble) = open(home.path(), "");
        assert_eq!(trouble.len(), 2, "{trouble:?}");
        assert!(trouble[0].starts_with("~/.config/blance/desktop.toml is damaged"), "{}", trouble[0]);
        shelf.write_settings().unwrap();
        shelf.write_presets().unwrap();
        assert_eq!(std::fs::read_to_string(config.join("desktop.toml.damaged")).unwrap(), "text_size = \"large");
        assert_eq!(std::fs::read_to_string(data.join("presets.json.damaged")).unwrap(), "[{");
        assert!(open(home.path(), "").1.is_empty());
    }

    #[test]
    fn settings_and_drafts_come_back_as_they_were() {
        let home = tempfile::tempdir().unwrap();
        let (shelf, _) = open(home.path(), "");
        let settings = Settings {
            language: Lang::Id,
            text_size: 135,
            model: Some("m".into()),
            hidden_models: ["a".to_owned()].into(),
            key: Some("key_7Kq2mZ0aBcDeFgHi".parse().unwrap()),
            ..Settings::default()
        };
        assert_eq!(shelf.note_settings(settings.clone()), None);
        shelf.write_settings().unwrap();
        let place = Place::Conversation(ConversationId::new("c1"));
        shelf.note_draft(place.clone(), Draft { text: "belum \u{1f642}".into(), ..Draft::default() });
        shelf.note_draft(Place::New, Draft { text: "x".into(), ..Draft::default() });
        shelf.note_draft(Place::New, Draft::default());
        shelf.write_drafts().unwrap();
        let (again, trouble) = open(home.path(), "");
        assert!(trouble.is_empty());
        assert_eq!(again.settings(), settings);
        let (start, _) = again.start();
        assert_eq!(start.drafts.len(), 1);
        assert_eq!((&start.drafts[0].0, start.drafts[0].1.text.as_str()), (&place, "belum \u{1f642}"));
    }
}
