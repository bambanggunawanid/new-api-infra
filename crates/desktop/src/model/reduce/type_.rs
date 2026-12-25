use std::time::Duration;

use crate::engine::Command;
use crate::model::{
    Before, ConversationId, Draft, Effect, FileRef, FileTrouble, MAX_ALL_FILES, MessageId, Notice, Place, PresetId,
    State, Step, Timer,
};

/// Typing has paused long enough to ask what the question could cost.
const COUNT_AFTER: Duration = Duration::from_millis(600);
/// Typing has paused long enough to keep the draft.
const KEEP_AFTER: Duration = Duration::from_secs(2);

impl State {
    pub(super) fn type_text(&mut self, place: &Place, text: String, out: &mut Step) {
        if self.draft(place).is_some_and(|d| d.text == text) {
            return;
        }
        self.draft_mut(place).text = text;
        self.draft_changed(place, out);
    }

    /// Every change of a draft: older numbers are out of date, and two timers start.
    pub(super) fn draft_changed(&mut self, place: &Place, out: &mut Step) {
        let draft = self.draft_mut(place);
        draft.revision += 1;
        if *place == Place::Preset {
            return;
        }
        let revision = draft.revision;
        if draft.is_empty() {
            draft.most = None;
        } else {
            out.push(Effect::After(COUNT_AFTER, Timer::Count(place.clone(), revision)));
        }
        out.push(Effect::After(KEEP_AFTER, Timer::Keep(place.clone(), revision)));
    }

    pub(super) fn count(&mut self, place: &Place, revision: u64, out: &mut Step) {
        let ready = self.draft(place).is_some_and(|d| d.revision == revision && !d.is_empty());
        if !ready || self.blocked().is_some() {
            return;
        }
        if let Some(ask) = self.draft_as_ask(place) {
            out.push(Effect::Engine(Command::Count { place: place.clone(), revision, ask: Box::new(ask) }));
        }
    }

    pub(super) fn pick_model(&mut self, place: &Place, model: String, out: &mut Step) {
        self.overlay = None;
        match self.target(place).map(|c| c.id.clone()) {
            Some(id) => self.change_head(&id, out, |c| c.model = model),
            None => self.draft_mut(place).model = Some(model),
        }
        self.draft_changed(place, out);
        out.push(Effect::Focus(place.clone()));
    }

    pub(super) fn pick_preset(&mut self, place: &Place, preset: Option<PresetId>, out: &mut Step) {
        self.overlay = None;
        let model =
            preset.as_ref().and_then(|id| self.presets.iter().find(|p| p.id == *id)).and_then(|p| p.model.clone());
        match self.target(place).map(|c| c.id.clone()) {
            Some(id) => self.change_head(&id, out, |c| {
                c.preset = preset;
                if let Some(model) = model {
                    c.model = model;
                }
            }),
            None => {
                let draft = self.draft_mut(place);
                draft.preset = preset;
                draft.model = model.or(draft.model.take());
            }
        }
        self.draft_changed(place, out);
        out.push(Effect::Focus(place.clone()));
    }

    pub(super) fn attached(&mut self, place: &Place, file: FileRef, out: &mut Step) {
        let draft = self.draft_mut(place);
        if draft.files.iter().any(|f| f.sha256 == file.sha256) {
            return;
        }
        let sum: u64 = draft.files.iter().map(|f| f.bytes).sum();
        if sum.saturating_add(file.bytes) > MAX_ALL_FILES {
            self.tell(Notice::File(FileTrouble::TooMuch), out);
            return;
        }
        draft.files.push(file);
        self.draft_changed(place, out);
    }

    pub(super) fn detach(&mut self, place: &Place, index: usize, out: &mut Step) {
        let draft = self.draft_mut(place);
        if index < draft.files.len() {
            draft.files.remove(index);
            self.draft_changed(place, out);
        }
    }

    /// Puts an old question into the field. Sending it makes a new branch; the old one stays.
    pub(super) fn edit(&mut self, conversation: &ConversationId, question: &MessageId, out: &mut Step) {
        let Some(text) = self.question_text(conversation, question) else { return };
        let files = self.conversations.get(conversation).and_then(|c| c.message(question)).map(|m| match &m.said {
            crate::model::Said::Question { files, .. } => files.clone(),
            crate::model::Said::Answer(_) => Vec::new(),
        });
        let place =
            if self.quick.conversation.as_ref() == Some(conversation) && self.open.as_ref() != Some(conversation) {
                Place::Quick
            } else {
                Place::Conversation(conversation.clone())
            };
        let draft = self.draft_mut(&place);
        if draft.edits.is_none() {
            draft.before =
                Some(Before { text: std::mem::take(&mut draft.text), files: std::mem::take(&mut draft.files) });
        }
        draft.edits = Some(question.clone());
        draft.text = text.to_string();
        draft.files = files.unwrap_or_default();
        self.draft_changed(&place, out);
        out.push(Effect::Fill(place.clone()));
        out.push(Effect::Focus(place));
    }

    pub(super) fn edit_last(&mut self, place: &Place, out: &mut Step) {
        let last = self.target(place).and_then(|c| Some((c.id.clone(), c.last_question()?.id.clone())));
        if let Some((conversation, question)) = last {
            self.edit(&conversation, &question, out);
        }
    }

    pub(super) fn cancel_edit(&mut self, place: &Place, out: &mut Step) {
        let draft = self.draft_mut(place);
        if draft.edits.take().is_some() {
            let before = draft.before.take().unwrap_or_default();
            (draft.text, draft.files) = (before.text, before.files);
            self.draft_changed(place, out);
            out.push(Effect::Fill(place.clone()));
            out.push(Effect::Focus(place.clone()));
        }
    }

    /// The app is about to end: keeps every draft that has changed since, without waiting for a pause in the typing.
    pub(super) fn leave(&mut self, out: &mut Step) {
        for (place, draft) in &mut self.drafts {
            if *place != Place::Preset && draft.kept != draft.revision {
                draft.kept = draft.revision;
                out.push(Effect::Engine(Command::KeepDraft { place: place.clone(), draft: draft.to_keep() }));
            }
        }
        out.push(Effect::Engine(Command::Quit));
    }

    /// Empties a field after its question was sent, or gives back what waited behind a changed one. Model and preset stay for the next one.
    pub(super) fn clear_draft(&mut self, place: &Place, out: &mut Step) {
        let old = self.drafts.remove(place).unwrap_or_default();
        let before = old.edits.and(old.before).unwrap_or_default();
        let draft = Draft {
            text: before.text,
            files: before.files,
            model: old.model,
            preset: old.preset,
            revision: old.revision,
            kept: old.kept,
            ..Draft::default()
        };
        self.drafts.insert(place.clone(), draft);
        self.draft_changed(place, out);
        out.push(Effect::Fill(place.clone()));
    }
}
