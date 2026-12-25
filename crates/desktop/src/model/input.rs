use std::path::PathBuf;
use std::time::Duration;

use blance_common::{Id, Key as KeyRef};
use blance_money::Micros;
use blance_shapes::CapPeriod;

use super::{ConversationId, KeySecret, Looks, MessageId, Notice, Overlay, Place, Preset, PresetId, Settings, View};
use crate::engine::{Command, Event};

/// Anything that can change the state.
#[derive(Clone, Debug)]
pub enum Input {
    /// The customer did something.
    Act(Act),
    /// The engine reported something.
    Engine(Event),
    /// A timer that an [`Effect::After`] asked for ran out.
    Timer(Timer),
    /// The engine has ended without being asked to, or a new one has taken its place (`false`).
    EngineGone(bool),
}

impl From<Act> for Input {
    fn from(act: Act) -> Self {
        Self::Act(act)
    }
}

/// What a customer can do.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Go(View),
    /// An empty field for a new conversation.
    New,
    Open(ConversationId),
    /// The conversation with this number in the list, from 0.
    OpenNumber(usize),
    /// The next (`1`) or the one before (`-1`) in the list.
    OpenNext(isize),
    Type {
        place: Place,
        text: String,
    },
    /// Puts the beginning of a question into the empty field of a new conversation. Nothing is sent.
    Suggest(String),
    Send(Place),
    Stop(ConversationId),
    Retry {
        conversation: ConversationId,
        answer: MessageId,
    },
    /// Goes on after an answer that broke off.
    Continue(ConversationId),
    Edit {
        conversation: ConversationId,
        question: MessageId,
    },
    EditLast(Place),
    CancelEdit(Place),
    /// Shows the answer or question before or after this one at the same place.
    Turn {
        conversation: ConversationId,
        message: MessageId,
        by: isize,
    },
    /// Halves the longest answer until the balance covers it, and sends again.
    Shorter {
        conversation: ConversationId,
        answer: MessageId,
    },
    CopyMessage {
        conversation: ConversationId,
        message: MessageId,
    },
    CopyLast,
    CopyCode,
    CopyText(String),
    CopySecret(KeySecret),
    /// The whole block of code that begins at this place of a message.
    CopyBlock {
        conversation: ConversationId,
        message: MessageId,
        at: usize,
    },
    PickModel {
        place: Place,
        model: String,
    },
    PickPreset {
        place: Place,
        preset: Option<PresetId>,
    },
    AttachPaths {
        place: Place,
        paths: Vec<PathBuf>,
    },
    AttachBytes {
        place: Place,
        name: String,
        mime: String,
        bytes: Vec<u8>,
    },
    Detach {
        place: Place,
        index: usize,
    },
    Rename {
        conversation: ConversationId,
        title: String,
    },
    Pin(ConversationId),
    Archive(ConversationId),
    Delete(ConversationId),
    Undo(ConversationId),
    /// Brings back every conversation that was deleted a moment ago.
    UndoAll,
    Export {
        conversation: Option<ConversationId>,
        as_: Export,
        to: PathBuf,
    },
    Filter(String),
    Show(Overlay),
    Close,
    Ask(String),
    /// Find in the open conversation, or back to its field when it is open already.
    OpenFind,
    Find(Option<String>),
    FindStep(isize),
    SignIn {
        device: bool,
    },
    CancelSignIn,
    SignOut,
    MakeKey {
        name: String,
        cap: Micros,
        period: CapPeriod,
    },
    SetCap {
        key: Id<KeyRef>,
        cap: Micros,
    },
    Pause {
        key: Id<KeyRef>,
        paused: bool,
    },
    UseKey(Id<KeyRef>),
    OpenKey(Option<Id<KeyRef>>),
    AddCredit,
    OpenLink(String),
    Set(Settings),
    Looks(Looks),
    TextSize(i8),
    SavePreset(Preset),
    DeletePreset(PresetId),
    DeleteAll,
    Dismiss(Notice),
    /// A main window is in front of the customer, or not.
    Seen(bool),
    QuickShown,
    /// The next quick question begins a new conversation.
    QuickNew,
    QuickHidden,
    /// The app is about to end.
    Leave,
}

/// How a conversation is written to a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Export {
    Markdown,
    Json,
    /// Everything, as one archive.
    Zip,
}

/// Timers the reducer asks for. A number in a timer is the revision it was started for; an older one does nothing.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Timer {
    /// Typing has paused: ask what it could cost.
    Count(Place, u64),
    /// Typing has paused longer: keep the draft.
    Keep(Place, u64),
    /// The time for Undo is over.
    Delete(ConversationId),
    /// A brief notice has been read.
    Fade(u64),
    /// The code of a sign-in is valid for one second less.
    Tick,
}

/// What must happen because of an input.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Engine(Command),
    After(Duration, Timer),
    /// Put this text into the field of a place, because it did not come from typing.
    Fill(Place),
    /// Put the cursor into the field of a place.
    Focus(Place),
    Copy(String),
    /// The same for a secret, which is never printed.
    CopySecret(KeySecret),
    /// Put the cursor into the field of Find and select what stands there.
    FocusFind,
    OpenPage(String),
    /// Read aloud by a screen reader, once.
    Announce(String),
    /// A notice of the operating system.
    Tell(Say),
    /// Move the conversation to the hit that Find stands on.
    Reveal,
    /// The language, theme, text size or shortcut changed.
    Restyle,
    /// Bring the main window to the front.
    Raise,
}

/// A notice for the operating system: a title and one sentence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Say {
    pub title: String,
    pub text: String,
    /// Opened when the notice is clicked.
    pub conversation: Option<ConversationId>,
}

/// How a step of the state ended.
pub type Step = Vec<Effect>;
