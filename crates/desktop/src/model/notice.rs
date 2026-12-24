use std::sync::Arc;

use blance_common::Secret;
use blance_money::Micros;

use super::{ConversationId, FileTrouble};

/// The secret of a new key on its way from the engine to the copy button. It is never printed, and wiped with its last
/// owner.
#[derive(Clone, Debug)]
pub struct KeySecret(Arc<Secret<String>>);

impl KeySecret {
    /// The secret itself: only for the line that shows it once and for the clipboard.
    pub fn expose(&self) -> &str {
        self.0.expose()
    }
}

impl From<String> for KeySecret {
    fn from(text: String) -> Self {
        Self(Arc::new(Secret::new(text)))
    }
}

impl From<&str> for KeySecret {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

impl PartialEq for KeySecret {
    fn eq(&self, other: &Self) -> bool {
        self.expose() == other.expose()
    }
}

impl Eq for KeySecret {}

impl PartialEq<str> for KeySecret {
    fn eq(&self, other: &str) -> bool {
        self.expose() == other
    }
}

/// Something the customer should know. Each kind is shown at most once at a time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    /// The sign-in is kept in a file, because the computer has no keychain.
    NoKeychain,
    /// The app ended unexpectedly last time; the note is on the disk.
    Crashed { report: String },
    /// The balance will not last much longer.
    LowBalance { left: Micros },
    /// The key the app spends with has reached its cap.
    CapReached { cap: Micros },
    /// A conversation was deleted and can still come back.
    Deleted { conversation: ConversationId, title: String },
    /// A file was not attached.
    File(FileTrouble),
    /// A file was written, for example an export.
    Saved { path: String },
    /// Something was copied.
    Copied,
    /// The shortcut for the quick window could not be set.
    NoShortcut,
    /// A new key was made; its secret is shown once.
    KeySecret { name: String, secret: KeySecret },
    /// A change needs the website, because a program must not widen its own allowance.
    InBrowser { page: String },
    /// Something did not work, in the server's or the computer's words.
    Trouble(String),
}

impl Notice {
    /// Notices that go away by themselves after some seconds.
    pub const fn is_brief(&self) -> bool {
        matches!(self, Self::Copied | Self::Saved { .. } | Self::File(_))
    }

    /// This one takes the place of the other. A notice that offers something only it can give never does: the way back to
    /// a deleted conversation, the only look at a secret.
    pub(super) fn same_kind(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Deleted { conversation: a, .. }, Self::Deleted { conversation: b, .. }) => a == b,
            (Self::KeySecret { secret: a, .. }, Self::KeySecret { secret: b, .. }) => a == b,
            _ => std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }
}
