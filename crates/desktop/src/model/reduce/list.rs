use std::time::Duration;

use super::UNDO;
use super::ask::meta;
use crate::engine::Command;
use crate::model::{
    Conversation, ConversationId, Effect, Finding, Notice, Overlay, Place, State, Step, Timer, View, find, one_line,
};

/// How many conversations keep their messages in memory beside the open one. The rest is read again from the disk.
const KEEP_LOADED: usize = 5;

impl State {
    pub(super) fn go(&mut self, view: View, out: &mut Step) {
        self.overlay = None;
        self.view = view;
        self.finding = None;
        if matches!(view, View::Home | View::Keys) && self.account.signed_in() {
            out.push(Effect::Engine(Command::Refresh));
        }
        if view == View::Chat {
            out.push(Effect::Focus(self.place()));
        }
        self.watch(out);
    }

    pub(super) fn new_conversation(&mut self, out: &mut Step) {
        self.open = None;
        self.go(View::Chat, out);
        out.push(Effect::Fill(Place::New));
    }

    pub(super) fn open(&mut self, id: &ConversationId, out: &mut Step) {
        let Some(conversation) = self.conversations.get(id) else { return };
        if !conversation.loaded {
            out.push(Effect::Engine(Command::Load(id.clone())));
        }
        self.open = Some(id.clone());
        self.used(id);
        self.go(View::Chat, out);
        let place = self.place();
        // A draft from the last start has no number yet.
        if let Some(revision) = self.draft(&place).filter(|d| !d.is_empty() && !d.most_is_fresh()).map(|d| d.revision) {
            out.push(Effect::After(Duration::from_millis(50), Timer::Count(place.clone(), revision)));
        }
        out.push(Effect::Fill(place));
        out.push(Effect::Raise);
    }

    pub(super) fn open_next(&mut self, by: isize, out: &mut Step) {
        let list: Vec<ConversationId> = self.listed().iter().map(|c| c.id.clone()).collect();
        let Ok(count) = isize::try_from(list.len()) else { return };
        if count == 0 {
            return;
        }
        let at =
            self.open.as_ref().and_then(|id| list.iter().position(|c| c == id)).and_then(|at| isize::try_from(at).ok());
        let next = at.map_or(0, |at| (at + by).rem_euclid(count));
        if let Some(id) = usize::try_from(next).ok().and_then(|at| list.get(at)).cloned() {
            self.open(&id, out);
        }
    }

    /// Remembers that a conversation was looked at, and forgets the messages of those not seen for long.
    pub(super) fn used(&mut self, id: &ConversationId) {
        self.recent.retain(|c| c != id);
        self.recent.insert(0, id.clone());
        for old in self.recent.iter().skip(KEEP_LOADED) {
            if self.open.as_ref() != Some(old)
                && self.quick.conversation.as_ref() != Some(old)
                && let Some(c) = self.conversations.get_mut(old)
            {
                c.unload();
            }
        }
    }

    /// Tells the engine what can be seen, so that everything else is sent less often.
    pub(super) fn watch(&self, out: &mut Step) {
        let main = self.open.clone().filter(|_| self.view == View::Chat && self.seen);
        let mut seen: Vec<ConversationId> =
            main.into_iter().chain(self.quick.conversation.clone().filter(|_| self.quick.shown)).collect();
        seen.dedup();
        out.push(Effect::Engine(Command::Watch(seen)));
    }

    pub(super) fn see(&mut self, seen: bool, out: &mut Step) {
        if self.seen != seen {
            self.seen = seen;
            self.watch(out);
        }
    }

    pub(super) fn change_head(&mut self, id: &ConversationId, out: &mut Step, change: impl FnOnce(&mut Conversation)) {
        if let Some(conversation) = self.conversations.get_mut(id).filter(|c| !c.read_only) {
            change(conversation);
            // A conversation without messages is not on the disk yet; its head goes with the first question.
            if !conversation.loaded || !conversation.messages().is_empty() {
                out.push(Effect::Engine(Command::Keep(meta(conversation))));
            }
        }
    }

    pub(super) fn rename(&mut self, id: &ConversationId, title: &str, out: &mut Step) {
        self.overlay = None;
        let title = one_line(title);
        if !title.is_empty() {
            self.change_head(id, out, |c| c.title = title);
        }
        out.push(Effect::Focus(self.place()));
    }

    pub(super) fn archive(&mut self, id: &ConversationId, out: &mut Step) {
        self.overlay = None;
        self.change_head(id, out, |c| c.archived = !c.archived);
        if self.open.as_ref() == Some(id) && self.current().is_some_and(|c| c.archived) {
            self.new_conversation(out);
        }
    }

    pub(super) fn delete(&mut self, id: &ConversationId, out: &mut Step) {
        self.overlay = None;
        self.stop(id, out);
        let Some(title) = self.conversations.get(id).map(|c| c.title.clone()) else { return };
        if self.deleted.insert(id.clone()) {
            out.push(Effect::After(UNDO, Timer::Delete(id.clone())));
            self.tell(Notice::Deleted { conversation: id.clone(), title }, out);
        }
        if self.quick.conversation.as_ref() == Some(id) {
            self.quick.conversation = None;
        }
        if self.open.as_ref() == Some(id) {
            self.new_conversation(out);
        }
    }

    pub(super) fn undo(&mut self, id: &ConversationId) {
        self.deleted.remove(id);
        self.notices.retain(|n| !matches!(&n.1, Notice::Deleted { conversation, .. } if conversation == id));
    }

    /// Takes a conversation out of memory after the time for Undo.
    pub(super) fn forget(&mut self, id: &ConversationId) {
        self.conversations.remove(id);
        self.drafts.remove(&Place::Conversation(id.clone()));
        self.recent.retain(|c| c != id);
        self.notices.retain(|n| !matches!(&n.1, Notice::Deleted { conversation, .. } if conversation == id));
    }

    pub(super) fn delete_all(&mut self, out: &mut Step) {
        self.overlay = None;
        // Answers that are being written are stopped first, so nothing is paid for that nobody can read.
        for id in self.conversations.keys().cloned().collect::<Vec<_>>() {
            self.stop(&id, out);
        }
        self.conversations.clear();
        self.drafts.clear();
        self.deleted.clear();
        self.recent.clear();
        self.quick.conversation = None;
        self.open = None;
        self.notices.retain(|n| !matches!(&n.1, Notice::Deleted { .. }));
        out.push(Effect::Engine(Command::DeleteAll));
        out.push(Effect::Fill(Place::New));
    }

    pub(super) fn show(&mut self, overlay: Overlay) {
        self.query.clear();
        self.found.clear();
        if let Overlay::Preset(preset) = &overlay {
            self.draft_mut(&Place::Preset).files = preset.files.clone();
        }
        self.overlay = Some(overlay);
    }

    pub(super) fn close(&mut self, out: &mut Step) {
        let quick = self.overlay.as_ref().is_some_and(Overlay::in_quick);
        if self.overlay.take().is_none() && self.finding.take().is_none() {
            return;
        }
        self.query.clear();
        self.found.clear();
        if quick {
            out.push(Effect::Focus(Place::Quick));
        } else if self.view == View::Chat {
            out.push(Effect::Focus(self.place()));
        }
    }

    /// Words typed into the panel in front. Only the search looks into the texts on the disk.
    pub(super) fn ask(&mut self, words: String, out: &mut Step) {
        // What was found for other words must not stand below these.
        self.found.clear();
        if self.overlay == Some(Overlay::Palette) && words.trim().chars().count() >= 2 {
            out.push(Effect::Engine(Command::Search(words.trim().to_owned())));
        }
        self.query = words;
    }

    /// Opens Find in the conversation. On another page it leads back to it first, because Find must be seen to be used.
    pub(super) fn open_find(&mut self, out: &mut Step) {
        if self.current().is_none() {
            return;
        }
        if self.view != View::Chat || self.overlay.is_some() {
            self.go(View::Chat, out);
        }
        match self.finding {
            Some(_) => out.push(Effect::FocusFind),
            None => self.finding = Some(Finding::default()),
        }
    }

    pub(super) fn find(&mut self, words: Option<String>, out: &mut Step) {
        let Some(words) = words else {
            self.finding = None;
            out.push(Effect::Focus(self.place()));
            return;
        };
        if self.current().is_none() {
            return;
        }
        self.finding = Some(Finding { words, ..Finding::default() });
        self.find_again();
        out.push(Effect::Reveal);
    }

    /// Counts the hits again after the words or the branch changed.
    pub(super) fn find_again(&mut self) {
        let Some(words) = self.finding.as_ref().map(|f| f.words.clone()) else { return };
        let hits = self.current().map(|c| find::hits(&c.path(), &words)).unwrap_or_default();
        if let Some(finding) = &mut self.finding {
            finding.at = finding.at.min(hits.len().saturating_sub(1));
            finding.hits = hits;
        }
    }

    pub(super) fn find_step(&mut self, by: isize, out: &mut Step) {
        self.find_again();
        if let Some(finding) = &mut self.finding
            && let Ok(count) = isize::try_from(finding.hits.len())
            && count > 0
        {
            let at = isize::try_from(finding.at).unwrap_or(0);
            finding.at = usize::try_from((at + by).rem_euclid(count)).unwrap_or(0);
            out.push(Effect::Reveal);
        }
    }
}
