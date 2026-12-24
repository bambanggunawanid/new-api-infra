use blance_common::{Id, Key as KeyRef, Zone};
use blance_money::Micros;
use blance_shapes::{Balance, Floor, Key, ModelCard, RequestRow};

use crate::model::{
    Conversation, ConversationId, Draft, End, FileRef, FileTrouble, Found, KeySecret, Message, MessageId, Place,
    Preset, Receipt, Session, Settings, SignIn, Update,
};

/// What the engine reports. The window accepts them in any order and more than once.
#[derive(Clone, Debug)]
pub enum Event {
    /// The disk has been read. The first event, sent as early as possible and before any network.
    Ready(Box<Start>),
    /// The server can be reached, or not.
    Online(bool),
    Session(Session),
    /// How far a sign-in is. `None`: it was given up.
    SigningIn(Option<SignIn>),
    /// The address of the website: `https://` and a host.
    Site(String),
    /// The account's time zone.
    Zone(Zone),
    Models(Vec<ModelCard>),
    Balance(Balance),
    Floor(Box<Floor>),
    /// All keys, which one this app got at sign-in, and which ones it has the secret of.
    Keys {
        keys: Vec<Key>,
        own: Option<Id<KeyRef>>,
        usable: Vec<Id<KeyRef>>,
    },
    /// One key changed.
    Key(Box<Key>),
    KeyGone(Id<KeyRef>),
    /// A key was made. The secret is shown once and is also kept for this app.
    KeyMade {
        key: Box<Key>,
        secret: KeySecret,
    },
    /// A change to a key did not happen. `page`: the customer can do it there, a program may not.
    KeyRefused {
        key: Option<Id<KeyRef>>,
        message: String,
        page: Option<String>,
    },
    /// The last requests of all keys, for Home.
    Requests(Vec<RequestRow>),
    /// One request began, moved on or ended.
    Request(Box<RequestRow>),
    Update(Option<Update>),
    /// Another program, usually the command line, has written in the folder of the conversations. `heads` are new or
    /// changed, `gone` were deleted there.
    Heads {
        heads: Vec<Conversation>,
        gone: Vec<ConversationId>,
    },
    /// Where the conversations are now, and their size in bytes.
    Folder(String, u64),
    /// The sign-in had to be stored in a file.
    NoKeychain,
    /// The messages of a conversation.
    Loaded {
        conversation: ConversationId,
        messages: Vec<Message>,
        read_only: bool,
    },
    /// The server accepted the question and set this much aside.
    Held {
        conversation: ConversationId,
        answer: MessageId,
        amount: Micros,
    },
    /// The next piece of an answer. Send it through a [`super::Joiner`].
    Text {
        conversation: ConversationId,
        answer: MessageId,
        piece: String,
    },
    /// What the answer cost so far, as the server counts it.
    SoFar {
        conversation: ConversationId,
        answer: MessageId,
        cost: Micros,
    },
    /// The answer is over. Exactly once, after its last text.
    Ended {
        conversation: ConversationId,
        answer: MessageId,
        end: End,
        receipt: Option<Receipt>,
    },
    /// The cost of an answer whose connection broke.
    Cost {
        conversation: ConversationId,
        answer: MessageId,
        receipt: Receipt,
    },
    /// The most a draft could cost.
    Counted {
        place: Place,
        revision: u64,
        most: Micros,
    },
    Found {
        words: String,
        hits: Vec<Found>,
    },
    Attached {
        place: Place,
        file: FileRef,
    },
    NotAttached {
        place: Place,
        trouble: FileTrouble,
    },
    Exported {
        path: String,
    },
    /// Something could not be done and nothing above says it.
    Trouble(String),
}

/// What the disk knows at the start.
#[derive(Clone, Debug, Default)]
pub struct Start {
    pub settings: Settings,
    pub presets: Vec<Preset>,
    /// Only the heads; the messages come with `Loaded`.
    pub conversations: Vec<Conversation>,
    pub drafts: Vec<(Place, Draft)>,
    /// The history folder and its size in bytes.
    pub folder: (String, u64),
    /// The note of a crash that was not shown yet.
    pub crash: Option<String>,
}
