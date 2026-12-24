use std::path::PathBuf;
use std::sync::Arc;

use blance_common::{Id, Key as KeyRef, Ms};
use blance_money::Micros;
use blance_shapes::CapPeriod;

use crate::model::{ConversationId, Draft, Export, FileRef, MessageId, Part, Place, Preset, PresetId, Settings};

/// What the window wants. Every command is an order without an answer of its own; results come as events.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Read the messages of a conversation. Answer: `Loaded`.
    Load(ConversationId),
    /// The conversations that can be seen now. They get text 30 times a second, all others once a second.
    Watch(Vec<ConversationId>),
    /// Write the head line of a conversation again: name, model, pinned, archived.
    Keep(Meta),
    /// How much could this cost? Answer: `Counted` with the same place and revision.
    Count {
        place: Place,
        revision: u64,
        ask: Box<Ask>,
    },
    /// Ask a model. Answers: `Held`, `Text` and `SoFar` in any number, then exactly one `Ended`; or only `Ended`.
    /// The question and `started` must be on the disk before the request leaves.
    Send(Box<Ask>),
    Stop {
        conversation: ConversationId,
        answer: MessageId,
    },
    /// The connection broke; find out what the answer cost. Answer: `Cost`.
    FindCost {
        conversation: ConversationId,
        answer: MessageId,
    },
    /// Search all texts on the disk. Answer: `Found` with the same words. A newer search ends an older one.
    Search(String),
    /// Keep what is typed, so that it survives the end of the app. An empty draft removes it.
    KeepDraft {
        place: Place,
        draft: Draft,
    },
    /// Copy files into the history folder. Answers: `Attached` or `NotAttached`, one for each file.
    AttachPaths {
        place: Place,
        paths: Vec<PathBuf>,
    },
    /// The same for a picture from the clipboard.
    AttachBytes {
        place: Place,
        name: String,
        mime: String,
        bytes: Vec<u8>,
    },
    /// Remove a conversation from the disk, now and for good.
    Delete(ConversationId),
    /// Remove all conversations and drafts from the disk.
    DeleteAll,
    /// Write one conversation, or all, to a file. Answer: `Exported`.
    Export {
        conversation: Option<ConversationId>,
        format: Export,
        to: PathBuf,
    },
    /// Sign in with the browser, or with a code on another device. Answers: `SigningIn`, then `Session`.
    SignIn {
        device: bool,
    },
    CancelSignIn,
    /// Ends the device on the server and forgets the stored sign-in. The conversations stay.
    SignOut,
    /// Home or Keys was opened: ask for floor, keys and requests again.
    Refresh,
    /// Answer: `KeyMade`, or `KeyRefused`.
    MakeKey {
        name: String,
        cap: Micros,
        period: CapPeriod,
    },
    /// Answer: `Key`, or `KeyRefused`.
    SetCap {
        key: Id<KeyRef>,
        cap: Micros,
    },
    /// Answer: `Key`, or `KeyRefused`.
    Pause {
        key: Id<KeyRef>,
        paused: bool,
    },
    KeepSettings(Box<Settings>),
    KeepPresets(Vec<Preset>),
    /// The app is about to end: finish writing, then close the events.
    Quit,
}

/// The head of a conversation as the history keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Meta {
    pub conversation: ConversationId,
    pub title: String,
    pub model: String,
    pub preset: Option<PresetId>,
    pub pinned: bool,
    pub archived: bool,
}

/// One question to a model, with everything that is needed to ask it.
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub meta: Meta,
    /// `None` for a retry: the question is already in the history.
    pub question: Option<NewQuestion>,
    /// The message the answer belongs to: the question.
    pub parent: MessageId,
    /// The id the answer gets.
    pub answer: MessageId,
    pub at: Ms,
    pub instructions: String,
    /// Longest answer in tokens. `None`: the model's own.
    pub longest: Option<u64>,
    /// The key to spend with. `None`: the one from sign-in.
    pub key: Option<Id<KeyRef>>,
    /// The turns of this branch; the last one is the question.
    pub parts: Vec<Part>,
}

/// A question that must be written to the history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewQuestion {
    pub id: MessageId,
    /// The answer it follows. `None` at the start of a conversation.
    pub parent: Option<MessageId>,
    pub text: Arc<str>,
    pub files: Vec<FileRef>,
}
