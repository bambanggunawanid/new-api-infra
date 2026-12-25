use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use blance_common::{Id, Key as KeyRef, Ms};
use blance_money::Micros;

use super::{
    Account, Conversation, ConversationId, Draft, Hit, Mint, Notice, Place, Preset, PresetId, Settings, Words,
};

/// The large parts of the main window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    Chat,
    Home,
    Keys,
    Settings,
}

/// A panel in front of the window. Only one at a time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Overlay {
    /// Search in conversations and commands.
    Palette,
    Models(Place),
    Presets(Place),
    /// What can be done with one conversation.
    Actions(ConversationId),
    Rename(ConversationId),
    Shortcuts,
    /// Make or change a preset.
    Preset(Preset),
    NewKey,
    SignOut,
    /// What to know before the history gets another folder.
    MoveHistory,
    DeleteAll,
}

impl Overlay {
    /// It stands in the quick window. Every other panel belongs to the main window.
    pub const fn in_quick(&self) -> bool {
        matches!(self, Self::Models(Place::Quick) | Self::Presets(Place::Quick))
    }
}

/// Words that were found in a conversation on the disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub conversation: ConversationId,
    /// Text around the hit.
    pub snippet: String,
}

/// Find inside the open conversation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Finding {
    pub words: String,
    pub hits: Vec<Hit>,
    /// Which hit the view stands on.
    pub at: usize,
}

/// The quick window.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Quick {
    /// The conversation its last question went to.
    pub conversation: Option<ConversationId>,
    /// The window is open. What nobody sees need not arrive thirty times a second.
    pub shown: bool,
}

/// What the Keys page is doing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyForm {
    /// The row that is open.
    pub open: Option<Id<KeyRef>>,
    /// Keys whose change is on its way to the server.
    pub waiting: BTreeSet<Id<KeyRef>>,
}

/// Everything the window shows.
#[derive(Clone, Debug)]
pub struct State {
    pub now: Ms,
    /// The engine has read the disk.
    pub ready: bool,
    pub online: bool,
    /// A main window is in front of the customer.
    pub seen: bool,
    pub view: View,
    pub account: Account,
    pub settings: Settings,
    /// The pattern of the key the app spends with. It stays when nobody is signed in, so old receipts look the same.
    pub pattern: u32,
    pub presets: Vec<Preset>,
    pub conversations: BTreeMap<ConversationId, Conversation>,
    /// The conversation in the main window. `None`: the empty field for a new one.
    pub open: Option<ConversationId>,
    pub quick: Quick,
    pub drafts: BTreeMap<Place, Draft>,
    pub overlay: Option<Overlay>,
    /// What is typed into the panel in front.
    pub query: String,
    /// What is typed above the list on the left.
    pub filter: String,
    /// What the engine found for [`State::query`] in the texts on the disk.
    pub found: Vec<Found>,
    pub finding: Option<Finding>,
    pub notices: Vec<(u64, Notice)>,
    pub key_form: KeyForm,
    /// Where the history is and how large.
    pub folder: Option<(String, u64)>,
    /// Deleted a moment ago, still on the disk until the time for Undo is over.
    pub(super) deleted: BTreeSet<ConversationId>,
    pub(super) mint: Mint,
    pub(super) notice_count: u64,
    /// The key and the cap that were already called used up.
    pub(super) said_cap: Option<(Id<KeyRef>, Micros)>,
    /// The engine has ended. Everything can be read, nothing can be asked.
    pub engine_gone: bool,
    /// The balance was already called low, so it is said once and not after every answer.
    pub(super) said_low: bool,
    /// Conversations in the order they were last opened, newest first.
    pub(super) recent: Vec<ConversationId>,
}

impl State {
    /// An app that knows nothing yet. `mint` makes the ids of this start.
    pub fn new(now: Ms, mint: Mint) -> Self {
        Self {
            now,
            ready: false,
            online: true,
            seen: true,
            view: View::Chat,
            account: Account::default(),
            settings: Settings::default(),
            pattern: 0,
            presets: Vec::new(),
            conversations: BTreeMap::new(),
            open: None,
            quick: Quick::default(),
            drafts: BTreeMap::new(),
            overlay: None,
            query: String::new(),
            filter: String::new(),
            found: Vec::new(),
            finding: None,
            notices: Vec::new(),
            key_form: KeyForm::default(),
            folder: None,
            deleted: BTreeSet::new(),
            mint,
            notice_count: 0,
            said_low: false,
            said_cap: None,
            engine_gone: false,
            recent: Vec::new(),
        }
    }

    /// The sentences in the customer's language.
    pub fn words(&self) -> Words {
        Words(self.settings.language)
    }

    /// The open conversation.
    pub fn current(&self) -> Option<&Conversation> {
        self.open.as_ref().and_then(|id| self.conversations.get(id))
    }

    /// The place of the field in the main window.
    pub fn place(&self) -> Place {
        self.open.clone().map_or(Place::New, Place::Conversation)
    }

    /// The conversation a question from this place goes to.
    pub fn target(&self, place: &Place) -> Option<&Conversation> {
        let id = match place {
            Place::New | Place::Preset => None,
            Place::Conversation(id) => Some(id),
            Place::Quick => self.quick.conversation.as_ref(),
        };
        id.and_then(|id| self.conversations.get(id))
    }

    /// What is being typed at a place.
    pub fn draft(&self, place: &Place) -> Option<&Draft> {
        self.drafts.get(place)
    }

    /// The conversations of the list on the left: pinned ones first, then by the last change. Archived ones appear
    /// only when they are searched for.
    pub fn listed(&self) -> Vec<&Conversation> {
        let filter = self.filter.trim().to_lowercase();
        let mut out: Vec<&Conversation> = self
            .conversations
            .values()
            .filter(|c| !self.deleted.contains(&c.id))
            .filter(|c| if filter.is_empty() { !c.archived } else { c.title.to_lowercase().contains(&filter) })
            .collect();
        out.sort_by(|a, b| (b.pinned, b.changed_at, &b.id).cmp(&(a.pinned, a.changed_at, &a.id)));
        out
    }

    /// The model a question from this place would go to.
    pub fn model(&self, place: &Place) -> Option<&str> {
        // Another program may have made a conversation without naming one.
        if let Some(conversation) = self.target(place).filter(|c| !c.model.is_empty()) {
            return Some(&conversation.model);
        }
        let known = |id: &&str| self.account.models.is_empty() || self.account.model(id).is_some();
        self.draft(place)
            .and_then(|d| d.model.as_deref())
            .or(self.settings.model.as_deref())
            .filter(known)
            .or_else(|| self.models().first().map(|m| m.id.as_str()))
    }

    /// The preset at a place.
    pub fn preset(&self, place: &Place) -> Option<&Preset> {
        let id: Option<&PresetId> = match self.target(place) {
            Some(conversation) => conversation.preset.as_ref(),
            None => self.draft(place).and_then(|d| d.preset.as_ref()),
        };
        id.and_then(|id| self.presets.iter().find(|p| p.id == *id))
    }

    /// The models that are offered for chat and not hidden.
    pub fn models(&self) -> Vec<&blance_shapes::ModelCard> {
        self.account
            .models
            .iter()
            .filter(|m| !self.settings.hidden_models.contains(&m.id))
            .filter(|m| m.endpoints.contains(&blance_shapes::Endpoint::Messages))
            .collect()
    }

    /// The key the app spends with.
    pub fn spending_key(&self) -> Option<&blance_shapes::Key> {
        self.settings.key.or(self.account.own_key).and_then(|id| self.account.key(id))
    }

    /// Why nothing can be sent from anywhere now, as a reason for the button. `None`: it can.
    pub fn blocked(&self) -> Option<Blocked> {
        if self.engine_gone {
            Some(Blocked::NoEngine)
        } else if self.account.update.as_ref().is_some_and(|u| u.needed) {
            Some(Blocked::TooOld)
        } else if !self.account.signed_in() {
            Some(Blocked::SignedOut)
        } else if !self.online {
            Some(Blocked::Offline)
        } else {
            None
        }
    }

    /// The name of a model as people say it. A model that is not offered any more keeps its id.
    pub fn model_name<'a>(&'a self, id: &'a str) -> &'a str {
        self.account.model(id).map_or(id, |m| m.name.as_str())
    }

    /// What is typed at a place could cost more than there is.
    pub fn short(&self, place: &Place) -> Option<Short> {
        let (_, most) = self.draft(place).filter(|d| !d.is_empty())?.most?;
        let free = self.account.balance?.free_idr_micro;
        if most > free {
            return Some(Short { most, left: free, by_cap: false });
        }
        let left = self.spending_key()?.left_idr_micro;
        (most > left).then_some(Short { most, left, by_cap: true })
    }

    /// What refused an answer is no longer in the way, so the same question may be asked again.
    pub fn is_settled(&self, why: &super::Refusal) -> bool {
        use blance_shapes::KeyState::{AtCap, Blocked, Expired, Paused};
        match why {
            super::Refusal::Balance { most, .. } => self.account.balance.is_some_and(|b| b.free_idr_micro >= *most),
            super::Refusal::Cap { .. } | super::Refusal::KeyStopped => {
                self.spending_key().is_some_and(|k| !matches!(k.state, AtCap | Paused | Expired | Blocked))
            }
            _ => true,
        }
    }

    /// How many answers are being written, in all conversations.
    pub fn running(&self) -> usize {
        self.conversations.values().filter(|c| c.is_running()).count()
    }

    /// The largest hold in a conversation, so that its strips of tiles can be compared with each other.
    pub fn largest_hold(conversation: &Conversation) -> Micros {
        conversation
            .messages()
            .iter()
            .filter_map(|m| m.answer())
            .filter_map(|a| a.cost().max(a.held))
            .max()
            .unwrap_or(Micros::ZERO)
    }

    /// The notice of a kind, if it is shown.
    pub fn notice(&self, is: impl Fn(&Notice) -> bool) -> Option<&Notice> {
        self.notices.iter().map(|n| &n.1).find(|n| is(n))
    }

    pub(super) fn draft_mut(&mut self, place: &Place) -> &mut Draft {
        self.drafts.entry(place.clone()).or_default()
    }

    /// The words above an answer that is asked again: text of a question for the field.
    pub(super) fn question_text(&self, conversation: &ConversationId, id: &super::MessageId) -> Option<Arc<str>> {
        let message = self.conversations.get(conversation)?.message(id)?;
        match &message.said {
            super::Said::Question { text, .. } => Some(text.clone()),
            super::Said::Answer(_) => None,
        }
    }
}

/// The most a question could cost is more than there is. The server decides; this only says it before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Short {
    pub most: Micros,
    /// What is there: free credit, or what the key may still spend.
    pub left: Micros,
    /// The cap of the key is in the way and not the balance.
    pub by_cap: bool,
}

/// Why nothing can be sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blocked {
    /// The part of the app that talks to the server has ended.
    NoEngine,
    TooOld,
    SignedOut,
    Offline,
}
