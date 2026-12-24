//! The one place where the state changes, split by topic.

mod account;
mod ask;
mod engine;
mod list;
mod type_;

use std::time::Duration;

use blance_common::Ms;

use super::pages::code_at;
use super::{Act, Conversation, Effect, Input, Notice, Overlay, Place, Say, SignIn, State, Step, Timer};
use crate::engine::Command;

/// How long Undo is offered after a conversation was deleted.
const UNDO: Duration = Duration::from_secs(10);
/// How long a brief notice stays.
const BRIEF: Duration = Duration::from_secs(5);

impl State {
    /// Takes one input. `now` is the only thing that comes from outside, so the same inputs always give the same state.
    pub fn take(&mut self, now: Ms, input: Input) -> Step {
        self.now = self.now.max(now);
        let mut out = Step::new();
        match input {
            Input::Act(act) => self.act(act, &mut out),
            Input::Engine(event) => self.engine(event, &mut out),
            Input::Timer(timer) => self.timer(timer, &mut out),
            Input::EngineGone(gone) => self.engine_gone(gone, &mut out),
        }
        out
    }

    fn act(&mut self, act: Act, out: &mut Step) {
        match act {
            Act::Type { place, text } => self.type_text(&place, text, out),
            Act::PickModel { place, model } => self.pick_model(&place, model, out),
            Act::PickPreset { place, preset } => self.pick_preset(&place, preset, out),
            Act::AttachPaths { place, paths } => out.push(Effect::Engine(Command::AttachPaths { place, paths })),
            Act::AttachBytes { place, name, mime, bytes } => {
                out.push(Effect::Engine(Command::AttachBytes { place, name, mime, bytes }));
            }
            Act::Detach { place, index } => self.detach(&place, index, out),
            Act::Edit { conversation, question } => self.edit(&conversation, &question, out),
            Act::EditLast(place) => self.edit_last(&place, out),
            Act::CancelEdit(place) => self.cancel_edit(&place, out),

            Act::Suggest(text) => {
                self.type_text(&Place::New, text, out);
                out.push(Effect::Fill(Place::New));
                out.push(Effect::Focus(Place::New));
            }
            Act::Send(place) => self.send(&place, out),
            Act::Stop(conversation) => self.stop(&conversation, out),
            Act::Retry { conversation, answer } => {
                self.retry(&conversation, &answer, None, out);
                // A button had the keyboard; the next thing to do is nearly always to write.
                out.push(Effect::Focus(self.place()));
            }
            Act::Continue(conversation) => self.go_on(&conversation, out),
            Act::Shorter { conversation, answer } => self.shorter(&conversation, &answer, out),
            Act::Turn { conversation, message, by } => {
                if let Some(c) = self.conversations.get_mut(&conversation) {
                    c.turn(&message, by);
                }
                self.find_again();
                out.push(Effect::Focus(self.place()));
            }
            Act::CopyMessage { conversation, message } => {
                let text = self.conversations.get(&conversation).and_then(|c| c.message(&message));
                if let Some(text) = text.map(|m| m.text().to_owned()) {
                    self.copy(text, out);
                }
            }
            Act::CopyLast => {
                let text = self.current().and_then(|c| c.last_answer()).map(|m| m.text().to_owned());
                if let Some(text) = text.filter(|t| !t.is_empty()) {
                    self.copy(text, out);
                }
            }
            Act::CopyCode => {
                let code = self.current().and_then(|c| c.last_answer()).and_then(|m| last_code(m.text()));
                if let Some(code) = code {
                    self.copy(code, out);
                }
            }
            Act::CopyText(text) => self.copy(text, out),
            Act::CopyBlock { conversation, message, at } => {
                let text = self.conversations.get(&conversation).and_then(|c| c.message(&message)).map(|m| m.text());
                if let Some(code) = text.and_then(|t| code_at(t, at)) {
                    self.copy(code, out);
                }
            }
            Act::CopySecret(secret) => {
                out.push(Effect::CopySecret(secret));
                self.tell(Notice::Copied, out);
            }

            Act::Go(view) => self.go(view, out),
            Act::New => self.new_conversation(out),
            Act::Open(id) => self.open(&id, out),
            Act::OpenNumber(n) => {
                if let Some(id) = self.listed().get(n).map(|c| c.id.clone()) {
                    self.open(&id, out);
                }
            }
            Act::OpenNext(by) => self.open_next(by, out),
            Act::Rename { conversation, title } => self.rename(&conversation, &title, out),
            Act::Pin(id) => self.change_head(&id, out, |c| c.pinned = !c.pinned),
            Act::Archive(id) => self.archive(&id, out),
            Act::Delete(id) => self.delete(&id, out),
            Act::Undo(id) => self.undo(&id),
            Act::UndoAll => {
                for id in std::mem::take(&mut self.deleted) {
                    self.undo(&id);
                }
            }
            Act::DeleteAll => self.delete_all(out),
            Act::Export { conversation, as_, to } => {
                self.overlay = None;
                out.push(Effect::Engine(Command::Export { conversation, format: as_, to }));
            }
            Act::Filter(text) => self.filter = text,
            Act::Show(overlay) => self.show(overlay),
            Act::Close => self.close(out),
            Act::Ask(words) => self.ask(words, out),
            Act::OpenFind => self.open_find(out),
            Act::Find(words) => self.find(words, out),
            Act::FindStep(by) => self.find_step(by, out),
            Act::Seen(seen) => self.see(seen, out),
            Act::QuickShown => {
                self.quick.shown = true;
                // Every question of a conversation pays for the ones before it, so a window that is opened again begins
                // a new one, unless its answer is still being written.
                if !self.target(&Place::Quick).is_some_and(Conversation::is_running) {
                    self.quick.conversation = None;
                }
                self.watch(out);
            }
            Act::QuickNew => {
                self.quick.conversation = None;
                self.watch(out);
                out.push(Effect::Focus(Place::Quick));
            }
            Act::QuickHidden => {
                self.quick.shown = false;
                if self.overlay.as_ref().is_some_and(Overlay::in_quick) {
                    self.overlay = None;
                }
                self.watch(out);
            }
            Act::Leave => self.leave(out),

            Act::Dismiss(notice) => self.notices.retain(|n| n.1 != notice),
            act => self.act_on_account(act, out),
        }
    }

    fn timer(&mut self, timer: Timer, out: &mut Step) {
        match timer {
            Timer::Count(place, revision) => self.count(&place, revision, out),
            Timer::Keep(place, revision) => {
                let draft = self.drafts.get_mut(&place).filter(|d| d.revision == revision && d.edits.is_none());
                if let Some(draft) = draft {
                    draft.kept = revision;
                    let draft = draft.clone();
                    out.push(Effect::Engine(Command::KeepDraft { place, draft }));
                }
            }
            Timer::Delete(id) => {
                if self.deleted.remove(&id) {
                    self.forget(&id);
                    out.push(Effect::Engine(Command::Delete(id)));
                }
            }
            Timer::Fade(number) => self.notices.retain(|n| n.0 != number),
            Timer::Tick => self.tick(out),
        }
    }

    /// Counts down in the window as long as a code waits to be typed.
    fn tick(&self, out: &mut Step) {
        if let Some(SignIn::Code { until, .. }) = &self.account.sign_in
            && *until > self.now
        {
            out.push(Effect::After(Duration::from_secs(1), Timer::Tick));
        }
    }

    /// Shows a notice instead of an older one of its kind. Brief ones ask for the timer that takes them away.
    fn tell(&mut self, notice: Notice, out: &mut Step) {
        self.notice_count += 1;
        let number = self.notice_count;
        if notice.is_brief() {
            out.push(Effect::After(BRIEF, Timer::Fade(number)));
        }
        out.push(Effect::Announce(self.words().notice(&notice)));
        self.notices.retain(|n| !n.1.same_kind(&notice));
        self.notices.push((number, notice));
    }

    fn copy(&mut self, text: String, out: &mut Step) {
        out.push(Effect::Copy(text));
        self.tell(Notice::Copied, out);
    }

    /// A notice of the operating system, but only when the customer wants them and is not looking anyway.
    fn tell_system(&self, say: Say, out: &mut Step) {
        if self.settings.notices && !self.seen {
            out.push(Effect::Tell(say));
        }
    }
}

/// The content of the last fenced code block in a text.
fn last_code(text: &str) -> Option<String> {
    let mut found = None;
    // The fence that is open, and what stands in it so far.
    let mut open: Option<(&str, String)> = None;
    for line in text.lines() {
        let bare = line.trim_start();
        match &mut open {
            Some((fence, _))
                if bare.trim_end().starts_with(*fence) && bare.trim().trim_matches(['`', '~']).is_empty() =>
            {
                found = open.take().map(|(_, code)| code);
            }
            Some((_, code)) => {
                code.push_str(line);
                code.push('\n');
            }
            None => {
                let mark = if bare.starts_with("```") { "```" } else { "~~~" };
                if bare.starts_with(mark) {
                    let length = bare.len() - bare.trim_start_matches(['`', '~']).len();
                    open = bare.get(..length).map(|fence| (fence, String::new()));
                }
            }
        }
    }
    // An answer that is still being written may end inside a block.
    open.map(|(_, code)| code).filter(|c| !c.is_empty()).or(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_block_of_code_is_found() {
        let text = "a\n```rust\nfn one() {}\n```\nb\n````\n```\ninner\n```\n````\nc";
        assert_eq!(last_code(text).as_deref(), Some("```\ninner\n```\n"));
        assert_eq!(last_code("```sh\nls\n").as_deref(), Some("ls\n"), "not closed yet");
        assert_eq!(last_code("no code"), None);
    }
}
