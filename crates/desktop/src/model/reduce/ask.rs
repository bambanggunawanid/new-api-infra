use blance_money::Micros;

use crate::engine::{Ask, Command, Meta, NewQuestion};
use crate::model::{
    Answer, Conversation, ConversationId, Effect, End, FileRef, Message, MessageId, Part, Phase, Place, Refusal, Said,
    State, Step, title_from,
};

/// The shortest answer worth paying for, in tokens.
const SHORTEST: u64 = 256;

impl State {
    /// Sends what is typed at a place. Does nothing while something is in the way; the text stays in the field, and
    /// the app never sends it later by itself, because that costs money.
    pub(super) fn send(&mut self, place: &Place, out: &mut Step) {
        let Some(draft) = self.draft(place).filter(|d| !d.is_empty()).cloned() else { return };
        if self.blocked().is_some() || self.target(place).is_some_and(|c| c.is_running() || c.read_only || !c.loaded) {
            return;
        }
        let Some(model) = self.model(place).map(str::to_owned) else { return };
        let id = match self.target(place).map(|c| c.id.clone()) {
            Some(id) => id,
            None => self.begin(place, &draft, &model),
        };
        let Some(conversation) = self.conversations.get_mut(&id) else { return };
        if conversation.model.is_empty() {
            conversation.model = model;
        }
        // An edited question stands where the old one stood; a new one follows the last answer that is shown.
        let parent = match draft.edits.as_ref().and_then(|old| conversation.message(old)) {
            Some(old) => old.parent.clone(),
            None => conversation.path().last().map(|m| m.id.clone()),
        };
        self.put(&id, parent, draft.text.trim(), draft.files, out);
        self.clear_draft(place, out);
    }

    /// Adds a question to a conversation and asks it.
    fn put(&mut self, id: &ConversationId, parent: Option<MessageId>, text: &str, files: Vec<FileRef>, out: &mut Step) {
        let (question, answer, now) = (self.mint.message(), self.mint.message(), self.now);
        let Some(conversation) = self.conversations.get_mut(id) else { return };
        let new = NewQuestion { id: question.clone(), parent: parent.clone(), text: text.into(), files };
        let said = Said::Question { text: new.text.clone(), files: new.files.clone() };
        conversation.add(Message { id: question.clone(), parent, at: now, said });
        self.start(id, &question, answer, Some(new), None, out);
    }

    /// Makes the conversation for the first question of an empty field.
    fn begin(&mut self, place: &Place, draft: &crate::model::Draft, model: &str) -> ConversationId {
        let id = self.mint.conversation();
        let title = title_from(&draft.text, draft.files.first().map_or("", |f| f.name.as_str()));
        let mut conversation = Conversation::new(id.clone(), title, model.to_owned(), self.now);
        conversation.preset.clone_from(&draft.preset);
        self.conversations.insert(id.clone(), conversation);
        self.used(&id);
        match place {
            Place::Quick => {
                self.quick.conversation = Some(id.clone());
                self.quick.shown = true;
            }
            Place::New | Place::Conversation(_) | Place::Preset => self.open = Some(id.clone()),
        }
        id
    }

    /// Adds an answer below `question` and asks the engine for it.
    fn start(
        &mut self,
        id: &ConversationId,
        question: &MessageId,
        answer: MessageId,
        new: Option<NewQuestion>,
        longest: Option<u64>,
        out: &mut Step,
    ) {
        let now = self.now;
        let Some(conversation) = self.conversations.get_mut(id) else { return };
        let said = Said::Answer(Answer::asked(conversation.model.clone()));
        conversation.add(Message { id: answer.clone(), parent: Some(question.clone()), at: now, said });
        let conversation = conversation.clone();
        let mut ask = self.ask_for(&conversation, conversation.parts_up_to(question), question.clone(), answer);
        ask.question = new;
        ask.longest = longest.or(ask.longest);
        self.watch(out);
        out.push(Effect::Engine(Command::Send(Box::new(ask))));
    }

    fn ask_for(&self, c: &Conversation, mut parts: Vec<Part>, parent: MessageId, answer: MessageId) -> Ask {
        let preset = c.preset.as_ref().and_then(|id| self.presets.iter().find(|p| p.id == *id));
        // The files of a preset stand with the first question, so the server can keep them in its cache.
        if let (Some(preset), Some(first)) = (preset, parts.first_mut()) {
            let mut files = preset.files.clone();
            files.append(&mut first.files);
            first.files = files;
        }
        Ask {
            meta: meta(c),
            question: None,
            parent,
            answer,
            at: self.now,
            instructions: preset.map(|p| p.instructions.clone()).unwrap_or_default(),
            longest: preset.and_then(|p| p.longest),
            key: self.settings.key,
            parts,
        }
    }

    /// What is typed at a place as a question, only to count what it could cost.
    pub(super) fn draft_as_ask(&self, place: &Place) -> Option<Ask> {
        let draft = self.draft(place)?;
        let part = Part { question: draft.text.trim().into(), files: draft.files.clone(), answer: None };
        let nobody = MessageId::new("draft");
        let (conversation, mut parts) = if let Some(conversation) = self.target(place) {
            let last = match draft.edits.as_ref().and_then(|old| conversation.message(old)) {
                Some(old) => old.parent.clone(),
                None => conversation.path().last().map(|m| m.id.clone()),
            };
            (conversation.clone(), last.map(|id| conversation.parts_up_to(&id)).unwrap_or_default())
        } else {
            let mut new =
                Conversation::new(ConversationId::new("draft"), String::new(), self.model(place)?.to_owned(), self.now);
            new.preset.clone_from(&draft.preset);
            (new, Vec::new())
        };
        if parts.last().is_some_and(|p| p.answer.is_none()) {
            parts.pop();
        }
        parts.push(part);
        Some(self.ask_for(&conversation, parts, nobody.clone(), nobody))
    }

    /// Asks the same question again. The first answer stays beside the new one.
    pub(super) fn retry(&mut self, id: &ConversationId, answer: &MessageId, longest: Option<u64>, out: &mut Step) {
        let busy = self.blocked().is_some();
        let Some(conversation) = self.conversations.get(id).filter(|c| !busy && !c.is_running() && !c.read_only) else {
            return;
        };
        let Some(question) = conversation.message(answer).and_then(|m| m.parent.clone()) else { return };
        let new = self.mint.message();
        self.start(id, &question, new, None, longest, out);
    }

    /// Asks the model to go on where the connection broke.
    pub(super) fn go_on(&mut self, id: &ConversationId, out: &mut Step) {
        // The words go straight into the conversation: the field belongs to the customer.
        let ready = |c: &&Conversation| !c.is_running() && !c.read_only && c.loaded;
        let Some(conversation) = self.conversations.get(id).filter(ready).filter(|_| self.blocked().is_none()) else {
            return;
        };
        let parent = conversation.path().last().map(|m| m.id.clone());
        let text = self.words().t("Continue exactly where you stopped.", "Lanjutkan persis dari tempat berhenti.");
        self.put(id, parent, text, Vec::new(), out);
        out.push(Effect::Focus(self.place()));
    }

    /// Tries again with an answer that the balance covers: the longest length shrinks with the missing money.
    pub(super) fn shorter(&mut self, id: &ConversationId, answer: &MessageId, out: &mut Step) {
        let Some(found) = self.conversations.get(id).and_then(|c| c.answer(answer)) else { return };
        let Some(End::Refused(Refusal::Balance { balance, most })) = found.end() else { return };
        let now = self.longest(id);
        // Nine tenths of the share, because the input costs the same however short the answer is.
        let share = |m: Micros| i128::from(m.get().max(0));
        let fits = i128::from(now) * share(*balance) * 9 / (share(*most).max(1) * 10);
        let longest = u64::try_from(fits).unwrap_or(0).max(SHORTEST).min(now);
        self.retry(id, answer, Some(longest), out);
    }

    fn longest(&self, id: &ConversationId) -> u64 {
        const USUAL: u64 = 16_000;
        let Some(conversation) = self.conversations.get(id) else { return USUAL };
        let preset = conversation.preset.as_ref().and_then(|p| self.presets.iter().find(|q| q.id == *p));
        let model = self.account.model(&conversation.model).map(|m| m.max_output_tokens.min(USUAL));
        preset.and_then(|p| p.longest).or(model).unwrap_or(USUAL)
    }

    pub(super) fn stop(&mut self, id: &ConversationId, out: &mut Step) {
        let Some(conversation) = self.conversations.get_mut(id) else { return };
        let running: Vec<MessageId> = conversation
            .messages()
            .iter()
            .filter(|m| m.answer().is_some_and(Answer::is_running))
            .map(|m| m.id.clone())
            .collect();
        for answer in running {
            if let Some(found) = conversation.answer_mut(&answer).filter(|a| a.phase != Phase::Stopping) {
                found.phase = Phase::Stopping;
                out.push(Effect::Engine(Command::Stop { conversation: id.clone(), answer }));
            }
        }
    }
}

/// The head line of a conversation.
pub(super) fn meta(c: &Conversation) -> Meta {
    Meta {
        conversation: c.id.clone(),
        title: c.title.clone(),
        model: c.model.clone(),
        preset: c.preset.clone(),
        pinned: c.pinned,
        archived: c.archived,
    }
}
