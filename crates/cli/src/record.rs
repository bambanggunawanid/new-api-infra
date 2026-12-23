//! The conversation of a question or a chat on this computer's disk.

use std::time::Duration;

use blance_client::ask::Turn;
use blance_client::attach::Attachment;
use blance_client::history::{
    Ask as Begin, Conversation, End, History, HistoryError, Meta, NewQuestion, Writer, stop, title_from,
};
use blance_common::{Id, Req};

use crate::app::{App, Payer};
use crate::args::Talk;
use crate::fail::{Done, Failure};

/// A conversation on this computer, or one that is not kept.
pub struct Record {
    pub history: History,
    /// Only while something is written: an open window must not keep other programs from the conversation.
    writer: Option<Writer>,
    /// The conversation between two answers.
    resting: Option<Conversation>,
    /// `false`: nothing is written.
    pub keep: bool,
    /// The newest message; the next question follows it.
    last: Option<String>,
    /// The answer that is being written.
    answer: Option<String>,
    question: Option<String>,
}

/// What was said before.
#[derive(Default)]
pub struct Before {
    pub conversation: Option<Conversation>,
    pub turns: Vec<Turn>,
    pub model: Option<String>,
    /// Files that were sent then and are gone now.
    pub gone: Vec<String>,
}

impl App {
    /// The folder with the conversations.
    pub fn history(&self) -> History {
        History::new(&self.places, self.config.settings.history_folder.as_deref(), self.clock.clone())
    }
}

impl Record {
    /// Opens the conversation that was asked for, or prepares a new one.
    pub fn open(app: &App, talk: &Talk) -> Done<(Self, Before)> {
        let keep = !talk.no_save && app.config.settings.save_history;
        let mut record = Self {
            history: app.history(),
            writer: None,
            resting: None,
            keep,
            last: None,
            answer: None,
            question: None,
        };
        let before = match (&talk.resume, talk.go_on) {
            (Some(id), _) => record.resume(id)?,
            (None, true) => record.resume("")?,
            (None, false) => Before::default(),
        };
        Ok((record, before))
    }

    /// Goes on with a conversation. The start of its id is enough; an empty one means the newest.
    pub fn resume(&mut self, start: &str) -> Done<Before> {
        let id = self.history.find(start)?;
        // The old one is given back first: it may be the same.
        (self.writer, self.resting) = (None, None);
        let conversation = if self.keep {
            let writer = self.history.write(&id)?;
            let conversation = writer.conversation().clone();
            self.writer = Some(writer);
            conversation
        } else {
            self.history.read(&id)?
        };
        let (turns, gone) = self.history.turns(&conversation, None);
        let branch = conversation.branch(None);
        self.last = branch.last().map(|message| message.id.clone());
        self.question = branch.iter().rfind(|message| !message.is_answer()).map(|message| message.id.clone());
        let model = Some(conversation.meta.model.clone()).filter(|model| !model.is_empty());
        Ok(Before { turns, gone, model, conversation: Some(conversation) })
    }

    /// Ends this conversation here; the next question begins a new one.
    pub fn close(&mut self) {
        (self.writer, self.last, self.answer, self.question) = (None, None, None, None);
        self.resting = None;
    }

    /// Lets other programs write in the conversation until the next question.
    pub fn rest(&mut self) {
        if let Some(writer) = self.writer.take() {
            self.resting = Some(writer.conversation().clone()).filter(|conversation| !conversation.messages.is_empty());
        }
    }

    /// Takes the conversation again. When somebody has deleted it meanwhile, the next question begins a new one.
    fn wake(&mut self) -> Result<(), HistoryError> {
        let Some(resting) = &self.resting else { return Ok(()) };
        match self.history.write(&resting.id) {
            Ok(writer) => (self.writer, self.resting) = (Some(writer), None),
            Err(HistoryError::Missing(_)) => self.close(),
            Err(error) => return Err(error),
        }
        Ok(())
    }

    pub fn id(&self) -> Option<&str> {
        self.conversation().map(|conversation| conversation.id.as_str())
    }

    /// Writes the question down before it leaves.
    pub fn ask(&mut self, text: &str, files: &[Attachment], model: &str) -> Done {
        if !self.keep {
            return Ok(());
        }
        self.wake().map_err(not_kept)?;
        let files = files.iter().map(|file| self.history.keep_file(file)).collect::<Result<Vec<_>, _>>();
        let files = files.map_err(not_kept)?;
        let new = NewQuestion { id: None, parent: self.last.clone(), text: text.to_owned(), files };
        let meta = |old: Meta| Meta { model: model.to_owned(), ..old };
        let writer = match &mut self.writer {
            Some(writer) => {
                writer.set_meta(&meta(writer.conversation().meta.clone())).map_err(not_kept)?;
                writer
            }
            None => {
                let fresh = Meta { title: title_from(text), ..Meta::default() };
                self.writer.insert(self.history.create(None, &meta(fresh)).map_err(not_kept)?)
            }
        };
        let (question, answer) = writer.begin(Begin::Question(new), None, model).map_err(not_kept)?;
        (self.question, self.answer) = (Some(question), Some(answer));
        Ok(())
    }

    /// The last question once more.
    pub fn ask_again(&mut self, model: &str) -> Done {
        self.wake().map_err(not_kept)?;
        if let (Some(writer), Some(question)) = (&mut self.writer, &self.question) {
            let (_, answer) = writer.begin(Begin::Again(question.clone()), None, model).map_err(not_kept)?;
            self.answer = Some(answer);
        }
        Ok(())
    }

    /// From here on a failure of the disk does not stop the answer: it is being paid for.
    pub fn number(&mut self, request: Option<Id<Req>>) {
        if let (Some(writer), Some(answer), Some(request)) = (&mut self.writer, &self.answer, request) {
            let _ = writer.request(answer, request);
        }
    }

    pub fn part(&mut self, text: &str) {
        if let (Some(writer), Some(answer)) = (&mut self.writer, &self.answer) {
            let _ = writer.part(answer, text);
        }
    }

    /// `false`: the end could not be written.
    pub fn done(&mut self, text: &str, end: &End) -> bool {
        let Some(answer) = self.answer.take() else { return true };
        let Some(writer) = &mut self.writer else { return true };
        let written = writer.done(&answer, text, end).is_ok();
        self.last = Some(answer);
        written
    }

    /// Adds a cost that was found after the end of the newest answer.
    pub fn settle(&mut self, end: &End) {
        if let Some(answer) = self.last.clone() {
            self.settle_one(&answer, end);
        }
    }

    /// The same for any answer of this conversation.
    pub fn settle_one(&mut self, answer: &str, end: &End) {
        if end.cost.is_none() {
            return;
        }
        let rested = self.resting.is_some();
        // When another program answers in it at this moment, the cost is looked up when the conversation is opened next.
        if self.wake().is_err() {
            return;
        }
        if let Some(writer) = &mut self.writer {
            let _ = writer.settle(answer, end);
        }
        if rested {
            self.rest();
        }
    }

    /// The answer that was written last.
    pub fn last_answer(&self) -> Option<&str> {
        self.last.as_deref().filter(|_| self.conversation().is_some())
    }

    pub fn conversation(&self) -> Option<&Conversation> {
        self.writer.as_ref().map(Writer::conversation).or(self.resting.as_ref())
    }

    /// The next question takes the place of the last one.
    pub fn back(&mut self) {
        let before = |conversation: &Conversation| {
            let question =
                conversation.branch(self.last.as_deref()).into_iter().rfind(|message| !message.is_answer())?;
            question.parent.clone()
        };
        self.last = self.conversation().and_then(before);
    }
}

fn not_kept(error: HistoryError) -> Failure {
    let failure = Failure::from(error);
    if failure.todo.is_some() { failure } else { failure.todo("To ask without keeping it: --no-save") }
}

/// Looks up what earlier answers cost whose end was never seen, for example because the computer went off.
pub async fn settle_earlier(payer: &Payer, history: &History, conversation: &Conversation) {
    let Some(account) = &payer.account else { return };
    let open: Vec<_> = conversation.open_answers().into_iter().filter(|answer| answer.request.is_some()).collect();
    if open.is_empty() || history.is_busy(&conversation.id) {
        return;
    }
    let Ok(mut writer) = history.write(&conversation.id) else { return };
    for answer in open.iter().take(5) {
        let Some(request) = answer.request else { continue };
        let Ok(Ok(receipt)) = tokio::time::timeout(Duration::from_secs(3), account.receipt(request)).await else {
            return;
        };
        let row = receipt.request;
        if row.state == blance_shapes::RequestState::Running {
            continue;
        }
        let known = conversation.message(&answer.id).and_then(|m| m.end());
        let end = End {
            stop: known.map_or_else(|| stop::CUT_OFF.to_owned(), |end| end.stop.clone()),
            input_tokens: row.input_tokens,
            output_tokens: row.output_tokens,
            cost: Some(row.cost_idr_micro),
            millis: row.total_ms,
        };
        let _ = writer.settle(&answer.id, &end);
    }
}
