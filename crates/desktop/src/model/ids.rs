use std::sync::Arc;

use serde::{Deserialize, Serialize};

macro_rules! id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub Arc<str>);

        impl $name {
            /// An id read from a file or sent by the server.
            pub fn new(text: impl Into<Arc<str>>) -> Self {
                Self(text.into())
            }

            /// The id as text.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
    };
}

id!(
    /// One conversation; also the name of its file.
    ConversationId
);
id!(
    /// A question or an answer inside a conversation.
    MessageId
);
id!(
    /// A saved set of model, instructions and length.
    PresetId
);

/// Makes ids that no other program makes: a random start chosen once, then a counter. The reducer stays a pure function.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mint {
    seed: Arc<str>,
    next: u64,
}

impl Mint {
    /// `seed` must be random for a real start and may be fixed in tests.
    pub fn new(seed: impl Into<Arc<str>>) -> Self {
        Self { seed: seed.into(), next: 0 }
    }

    fn text(&mut self, letter: char) -> Arc<str> {
        self.next += 1;
        format!("{letter}{}{:04}", self.seed, self.next).into()
    }

    /// The id of a new conversation.
    pub fn conversation(&mut self) -> ConversationId {
        ConversationId(self.text('c'))
    }

    /// The id of a new question or answer.
    pub fn message(&mut self) -> MessageId {
        MessageId(self.text('m'))
    }

    /// The id of a new preset.
    pub fn preset(&mut self) -> PresetId {
        PresetId(self.text('p'))
    }
}
