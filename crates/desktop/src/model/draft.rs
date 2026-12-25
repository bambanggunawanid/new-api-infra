use serde::{Deserialize, Serialize};

use super::{ConversationId, MessageId, PresetId};

/// Largest single file that can be attached: 20 MB.
pub const MAX_FILE: u64 = 20 * 1024 * 1024;
/// Largest sum of the files of one question. A request may have 32 MiB, and files grow by a third on the way.
pub const MAX_ALL_FILES: u64 = 23 * 1024 * 1024;

/// Where something is being typed.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "in", content = "id")]
pub enum Place {
    /// A conversation that does not exist yet.
    New,
    Conversation(ConversationId),
    /// The quick window.
    Quick,
    /// The preset that is being changed. Only its files are kept here.
    Preset,
}

/// A question that is not sent yet.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Draft {
    pub text: String,
    pub files: Vec<FileRef>,
    /// Model and preset for a place without a conversation.
    pub model: Option<String>,
    pub preset: Option<PresetId>,
    /// The question this will replace.
    #[serde(skip)]
    pub edits: Option<MessageId>,
    /// What was in the field before the edit began.
    #[serde(skip)]
    pub before: Option<Before>,
    /// Counts the changes, so a late timer or answer knows that it is old.
    #[serde(skip)]
    pub revision: u64,
    /// The revision that the engine was asked to keep.
    #[serde(skip)]
    pub kept: u64,
    /// The most this could cost, and the revision it was counted for.
    #[serde(skip)]
    pub most: Option<(u64, blance_money::Micros)>,
}

/// Words and files that wait while an earlier question is being changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Before {
    pub text: String,
    pub files: Vec<FileRef>,
}

impl Draft {
    /// What must outlive the app: while an earlier question is being changed, that is what waits behind it.
    pub fn to_keep(&self) -> Self {
        match (&self.edits, &self.before) {
            (Some(_), Some(before)) => Self {
                text: before.text.clone(),
                files: before.files.clone(),
                model: self.model.clone(),
                preset: self.preset.clone(),
                ..Self::default()
            },
            _ => self.clone(),
        }
    }

    /// Nothing to send.
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.files.is_empty()
    }

    /// The number is for exactly this text.
    pub fn most_is_fresh(&self) -> bool {
        self.most.is_some_and(|(revision, _)| revision == self.revision)
    }
}

/// A file that belongs to a question. The content is stored once, under its hash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRef {
    pub name: String,
    pub sha256: String,
    pub bytes: u64,
    pub mime: String,
}

/// What a file is, for its sign in the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Image,
    Pdf,
    Text,
}

/// Why a file was not attached.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileTrouble {
    /// Not an image, a PDF or text.
    Kind(String),
    TooLarge(String),
    /// Together with the others.
    TooMuch,
    Unreadable(String),
}

/// What a file is by its name; `None` when it cannot be attached. The engine looks at the content as well.
pub fn kind_of(name: &str) -> Option<FileKind> {
    const TEXT: [&str; 46] = [
        "txt", "md", "markdown", "csv", "tsv", "json", "jsonl", "yaml", "yml", "toml", "ini", "cfg", "conf", "env",
        "xml", "html", "css", "scss", "js", "jsx", "ts", "tsx", "rs", "py", "go", "java", "kt", "c", "h", "cpp", "hpp",
        "cs", "rb", "php", "swift", "sh", "bash", "ps1", "sql", "log", "tex", "diff", "patch", "lua", "dart", "vue",
    ];
    let end = name.rsplit_once('.').map(|(_, end)| end.to_ascii_lowercase());
    match end.as_deref() {
        Some("png" | "jpg" | "jpeg" | "webp" | "gif") => Some(FileKind::Image),
        Some("pdf") => Some(FileKind::Pdf),
        Some(end) if TEXT.contains(&end) => Some(FileKind::Text),
        None if ["Dockerfile", "Makefile", "README", "LICENSE"].contains(&name) => Some(FileKind::Text),
        _ => None,
    }
}
