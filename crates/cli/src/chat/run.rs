//! The full screen at work: keys, the answer that arrives, and what the server says beside it, one after the other in one
//! loop.

use std::io::Write;
use std::mem::ManuallyDrop;
use std::time::Duration;

use blance_client::ask::{Answer, Lost, Models, Part, Question, Turn};
use blance_client::history::to_markdown;
use blance_common::{Id, Ms, Req};
use blance_shapes::{Floor, Key};
use blance_tiles::cells::Depth;
use blance_tiles::colour::{Rgb, nearest_256};
use crossterm::event::{DisableBracketedPaste, EnableBracketedPaste, Event, EventStream, KeyEventKind};
use futures_util::StreamExt;
use futures_util::future::BoxFuture;
use futures_util::stream::FuturesUnordered;
use ratatui::DefaultTerminal;
use ratatui::buffer::Buffer;
use ratatui::style::Color;
use tokio::time::{Instant, sleep_until};

use super::Start;
use super::keys::{Command, Wish};
use super::overlay::Overlay;
use super::plain::farewell;
use super::state::{Chat, Message, Running, Who};
use super::view;
use crate::app::{App, Cards, Payer};
use crate::fail::{Done, Failure};
use crate::record::Record;
use crate::screen::paint::Ink;
use crate::screen::text::{rp, rp_exact};
use crate::talk::{self, Told};

/// The shortest time between two drawings.
const FRAME: Duration = Duration::from_millis(33);
/// The estimate waits until somebody stops typing.
const REST: Duration = Duration::from_millis(150);
/// Above this the estimate would hold up the keys.
const LARGE: usize = 4 * 1024 * 1024;

/// The screen, given back to the shell however the program ends.
///
/// The terminal is not dropped by itself: it would show the cursor again and complain on a standard error that may be gone
/// together with the window, and that would be a crash.
struct Screen(ManuallyDrop<DefaultTerminal>);

impl Screen {
    fn open() -> Done<Self> {
        let terminal = ratatui::try_init()?;
        let screen = Self(ManuallyDrop::new(terminal));
        // Pasted lines arrive as one text. The other code makes the wheel send arrow keys.
        crossterm::execute!(std::io::stdout(), EnableBracketedPaste, crossterm::style::Print("\u{1b}[?1007h"))?;
        Ok(screen)
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = crossterm::execute!(std::io::stdout(), DisableBracketedPaste, crossterm::style::Print("\u{1b}[?1007l"));
        let _ = self.0.show_cursor();
        let _ = ratatui::try_restore();
    }
}

pub async fn run(app: &mut App, start: Start) -> Done {
    let mut talk = Talk::new(app, start).await;
    let done = {
        let mut screen = Screen::open()?;
        talk.go(&mut screen.0).await
    };
    if talk.gone {
        // Nobody is there to read a farewell.
        return Err(Failure::silent(1));
    }
    let (id, spent) = (talk.record.id().map(str::to_owned), talk.chat.spent);
    let asked = !talk.turns.is_empty();
    done?;
    farewell(app, id.as_deref().filter(|_| asked), spent)
}

struct Talk<'a> {
    app: &'a mut App,
    payer: Payer,
    record: Record,
    system: Option<String>,
    chat: Chat,
    /// What the model is told: the messages with their files.
    turns: Vec<Turn>,
    /// The last question, when no answer came.
    unanswered: Option<Turn>,
    live: Option<Live>,
    beside: FuturesUnordered<BoxFuture<'static, Beside>>,
    /// Counts conversations, so that a late cost does not land in another one.
    number: u32,
    /// Counts the looks at the balance: an earlier one that took longer must not cover the newest.
    looks: u32,
    typed_at: Option<Instant>,
    /// The window was closed.
    gone: bool,
}

/// The answer that is running.
struct Live {
    work: Work,
    text: String,
    begun: Ms,
    model: String,
    request: Option<Id<Req>>,
    lowered_to: Option<u64>,
}

enum Work {
    Asking(BoxFuture<'static, Result<Answer, Box<Lost>>>),
    Reading(Box<Answer>),
}

enum Step {
    Asked(Result<Box<Answer>, Box<Lost>>),
    Read(Result<Option<Part>, Box<Lost>>),
}

/// What arrives beside an answer.
enum Beside {
    Floor { look: u32, floor: Option<Box<Floor>> },
    Key(Option<Box<Key>>),
    Cost { number: u32, at: usize, answer: Option<String>, told: Box<Told> },
}

impl Live {
    async fn step(live: &mut Option<Self>) -> Step {
        match live {
            Some(Self { work: Work::Asking(asking), .. }) => Step::Asked(asking.await.map(Box::new)),
            Some(Self { work: Work::Reading(answer), .. }) => Step::Read(answer.next().await),
            None => std::future::pending().await,
        }
    }
}

impl<'a> Talk<'a> {
    async fn new(app: &'a mut App, start: Start) -> Self {
        let Start { payer, choice, files, record, before, system } = start;
        let cards =
            app.cards(&payer, false).await.unwrap_or(Cards { list: vec![choice.card.clone()], priced: choice.priced });
        let mut chat = Chat::new(choice, cards, app.local_when(), app.out.paint.theme);
        chat.files = files;
        chat.pictures = app.out.paint.has_colours();
        if let Some(conversation) = &before.conversation {
            chat.show(conversation);
        }
        if !before.gone.is_empty() {
            chat.say(&format!("Not on this computer any more: {}", before.gone.join(", ")));
        }
        let mut talk = Self {
            app,
            payer,
            record,
            system,
            chat,
            turns: before.turns,
            unanswered: None,
            live: None,
            beside: FuturesUnordered::new(),
            number: 0,
            looks: 0,
            typed_at: Some(Instant::now()),
            gone: false,
        };
        talk.look_at_floor();
        if let (Some(account), Some(id)) = (talk.payer.account.clone(), talk.payer.key) {
            talk.beside.push(Box::pin(async move { Beside::Key(account.key(id).await.ok().map(Box::new)) }));
        }
        talk
    }

    async fn go(&mut self, terminal: &mut DefaultTerminal) -> Done {
        let mut keys = EventStream::new();
        let mut ended = Box::pin(asked_to_end());
        let (mut dirty, mut drawn) = (true, Instant::now() - FRAME);
        loop {
            if dirty && drawn.elapsed() >= FRAME {
                self.draw(terminal)?;
                (dirty, drawn) = (false, Instant::now());
            }
            // The next frame, or the next second of a running answer.
            let wake = if dirty { drawn + FRAME } else { drawn + Duration::from_secs(1) };
            let rested = self.typed_at.map_or(wake, |at| at + REST);
            tokio::select! {
                key = keys.next() => {
                    match key {
                        Some(Ok(event)) => if !self.event(event, terminal)? { break },
                        // The terminal is gone.
                        Some(Err(_)) | None => {
                            self.gone = true;
                            break;
                        }
                    }
                    dirty = true;
                }
                step = Live::step(&mut self.live) => {
                    self.step(step);
                    dirty = true;
                }
                Some(beside) = self.beside.next() => {
                    self.beside(beside);
                    dirty = true;
                }
                () = sleep_until(rested), if self.typed_at.is_some() => {
                    self.typed_at = None;
                    self.estimate();
                    dirty = true;
                }
                () = sleep_until(wake), if dirty || self.live.is_some() => dirty = true,
                closed = &mut ended => {
                    self.gone = closed;
                    break;
                }
            }
        }
        // Whatever ended the screen: the model stops, and the answer so far is on the disk.
        self.stop();
        Ok(())
    }

    fn draw(&mut self, terminal: &mut DefaultTerminal) -> Done {
        self.chat.when.now = self.app.now();
        let depth = self.app.out.paint.depth;
        terminal.draw(|frame| {
            view::draw(frame, &mut self.chat);
            lower(frame.buffer_mut(), depth);
        })?;
        Ok(())
    }

    /// `false`: the end.
    fn event(&mut self, event: Event, terminal: &mut DefaultTerminal) -> Done<bool> {
        let wish = match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => self.chat.press(key),
            Event::Paste(text) => {
                self.chat.paste(&text.replace("\r\n", "\n").replace('\r', "\n"));
                Wish::Nothing
            }
            Event::Resize(..) => {
                terminal.autoresize()?;
                Wish::Nothing
            }
            _ => Wish::Nothing,
        };
        self.typed_at = Some(Instant::now());
        let done = match wish {
            Wish::Nothing => Ok(()),
            Wish::Quit => return Ok(false),
            Wish::Stop => {
                self.stop();
                Ok(())
            }
            Wish::Send(text) => self.send(text),
            Wish::Copy(text) => {
                copy(&text).map(|()| self.chat.note = Some((Ink::Added, "Copied the last code.".to_owned())))
            }
            Wish::Open(id) => self.open(&id),
            Wish::Do(Command::Quit) => return Ok(false),
            Wish::Do(command) => self.command(command),
        };
        if let Err(failure) = done {
            self.tell(&failure);
        }
        Ok(true)
    }

    fn tell(&mut self, failure: &Failure) {
        let todo = failure.todo.as_deref().map(|todo| format!(" {}", todo.replace('\n', " "))).unwrap_or_default();
        self.chat.note = Some((Ink::Stop, format!("{}{todo}", failure.what)));
    }

    fn command(&mut self, command: Command) -> Done {
        let busy = self.live.is_some();
        match command {
            Command::New | Command::History | Command::Again | Command::Edit if busy => {
                self.chat.say("The answer is still being written. Esc stops it.");
            }
            Command::New => {
                self.record.close();
                self.turns.clear();
                self.unanswered = None;
                self.chat.clear();
                self.number += 1;
            }
            Command::Model(None) => {
                let cards = &self.chat.cards;
                self.chat.overlay = Some(Overlay::models(&cards.list, cards.priced, &self.chat.choice.card.id));
            }
            Command::Model(Some(id)) => {
                self.chat.choice = talk::pick(&self.chat.cards, Some(&id))?;
                talk::check_files(&self.chat.files, &self.chat.choice)?;
            }
            Command::File(None) => self.chat.say("Name a file: /file PATH"),
            Command::File(Some(path)) => {
                let new = talk::files(&[&path], &self.chat.choice)?;
                self.chat.files.extend(new);
            }
            Command::History => {
                let heads = self.record.history.list()?;
                if heads.is_empty() {
                    self.chat.say("There is no earlier conversation.");
                } else {
                    self.chat.overlay = Some(Overlay::conversations(heads, &self.chat.when));
                }
            }
            Command::Again => return self.again(),
            Command::Edit => self.edit(),
            Command::Save(path) => return self.save(path),
            Command::Cost => {
                let left = self.chat.balance.map(|b| format!(", {} left", rp(b))).unwrap_or_default();
                let text = format!("This chat has cost {}{left}.", rp_exact(self.chat.spent));
                self.chat.note = Some((Ink::Strong, text));
            }
            Command::Help => self.chat.overlay = Some(Overlay::Help),
            Command::Quit | Command::Unknown(_) => {}
        }
        Ok(())
    }

    fn send(&mut self, text: String) -> Done {
        talk::check_files(&self.chat.files, &self.chat.choice)?;
        self.record.ask(&text, &self.chat.files, &self.chat.choice.card.id)?;
        let files = std::mem::take(&mut self.chat.files);
        let names = files.iter().map(|file| file.name.clone()).collect();
        self.chat.messages.push(Message::yours(text.clone(), names));
        self.chat.set_input("");
        self.unanswered = None;
        self.turns.push(Turn::user(text).with(files));
        self.ask();
        Ok(())
    }

    /// Asks the model for the next turn.
    fn ask(&mut self) {
        let choice = &self.chat.choice;
        let question = talk::question(choice, self.system.as_deref(), self.turns.clone(), None);
        let model = question.model.clone();
        self.chat.messages.push(Message::answer(choice.card.name.clone()));
        self.chat.top = None;
        self.chat.estimate = None;
        self.chat.running = Some(Running { since: self.app.now(), thinking: false });
        self.live = Some(Live {
            work: Work::Asking(Box::pin(asking(self.payer.models.clone(), question))),
            text: String::new(),
            begun: self.app.now(),
            model,
            request: None,
            lowered_to: None,
        });
    }

    fn again(&mut self) -> Done {
        self.turns.extend(self.unanswered.take());
        if self.chat.last_question().is_none() || self.turns.is_empty() {
            self.chat.say("There is no question yet.");
            return Ok(());
        }
        if self.turns.last().is_some_and(|turn| turn.role == blance_client::ask::Role::Assistant) {
            self.turns.pop();
        }
        self.record.ask_again(&self.chat.choice.card.id)?;
        while self.chat.messages.last().is_some_and(|message| message.who != Who::You) {
            self.chat.messages.pop();
        }
        self.ask();
        Ok(())
    }

    /// Takes the last question back into the place to write. The old one stays on the disk.
    fn edit(&mut self) {
        let answered = self.unanswered.is_none();
        self.turns.extend(self.unanswered.take());
        while let Some(turn) = self.turns.pop() {
            if turn.role == blance_client::ask::Role::User {
                self.chat.set_input(&turn.text);
                self.chat.files = turn.files;
                break;
            }
        }
        while let Some(message) = self.chat.messages.pop() {
            if message.who == Who::You {
                break;
            }
        }
        if answered {
            self.record.back();
        }
    }

    fn save(&mut self, path: Option<std::path::PathBuf>) -> Done {
        let Some(conversation) = self.record.conversation() else {
            self.chat.say("Nothing is kept of this chat, so there is nothing to save.");
            return Ok(());
        };
        let path = path.unwrap_or_else(|| format!("{}.md", conversation.id).into());
        let text = to_markdown(conversation, &self.chat.when.zone);
        let shown = path.display().to_string();
        let mut options = std::fs::OpenOptions::new();
        let written =
            options.write(true).create_new(true).open(&path).and_then(|mut file| file.write_all(text.as_bytes()));
        match written {
            Ok(()) => self.chat.note = Some((Ink::Added, format!("Wrote {shown}."))),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                self.chat.say(&format!("{shown} is there already. Choose another name."));
            }
            Err(error) => self.chat.say(&format!("{shown} cannot be written: {error}.")),
        }
        Ok(())
    }

    fn open(&mut self, id: &str) -> Done {
        let keep = std::mem::replace(&mut self.record.keep, true);
        let before = self.record.resume(id);
        self.record.keep = keep;
        let before = before?;
        self.record.rest();
        if let Some(model) = &before.model
            && let Ok(choice) = talk::pick(&self.chat.cards, Some(model))
        {
            self.chat.choice = choice;
        }
        self.number += 1;
        self.turns = before.turns;
        self.unanswered = None;
        if let Some(conversation) = &before.conversation {
            self.chat.show(conversation);
        }
        if !before.gone.is_empty() {
            self.chat.say(&format!("Not on this computer any more: {}", before.gone.join(", ")));
        }
        Ok(())
    }

    fn step(&mut self, step: Step) {
        let Some(live) = &mut self.live else { return };
        let told = match step {
            Step::Asked(Ok(answer)) => {
                (live.request, live.lowered_to) = (answer.request_id(), answer.lowered_to());
                self.record.number(live.request);
                live.work = Work::Reading(answer);
                return;
            }
            Step::Read(Ok(Some(Part::Text(piece)))) => {
                live.text.push_str(&piece);
                self.record.part(&live.text);
                if let Some(message) = self.chat.messages.last_mut() {
                    message.push(&piece);
                }
                if let Some(running) = &mut self.chat.running {
                    running.thinking = false;
                }
                return;
            }
            Step::Read(Ok(Some(Part::Thinking(_)))) => {
                if let Some(running) = &mut self.chat.running {
                    running.thinking = true;
                }
                return;
            }
            Step::Read(Ok(Some(Part::Done(finished)))) => Told::finished(String::new(), *finished),
            Step::Read(Ok(None)) => Told::stopped(String::new(), &live.model, live.request),
            Step::Asked(Err(lost)) | Step::Read(Err(lost)) => Told::lost(String::new(), &lost, self.payer.key),
        };
        self.end(told);
    }

    /// Stops the model. What it had written stays, and is paid.
    fn stop(&mut self) {
        if let Some(live) = &self.live {
            let told = Told::stopped(String::new(), &live.model, live.request);
            self.end(told);
        }
    }

    fn end(&mut self, mut told: Told) {
        // Dropping the answer closes the connection, which is what stops the model.
        let Some(live) = self.live.take() else { return };
        told.text = live.text;
        told.request = told.request.or(live.request);
        told.lowered_to = live.lowered_to;
        told.millis = Some(i64::try_from(self.app.now().since(live.begun).as_millis()).unwrap_or(i64::MAX));
        if !self.record.done(&told.text, &told.end()) {
            self.chat.say("The end of this answer could not be written to the disk.");
        }
        self.chat.finish(&told);
        let silent = told.text.is_empty();
        if !silent {
            self.turns.push(Turn::assistant(told.text.clone()));
        }
        if told.is_open() {
            let (payer, number, at) = (self.payer.clone(), self.number, self.chat.messages.len().saturating_sub(1));
            let answer = self.record.last_answer().map(str::to_owned);
            self.beside.push(Box::pin(async move {
                talk::find_cost(&payer, &mut told, live.begun).await;
                Beside::Cost { number, at, answer, told: Box::new(told) }
            }));
        }
        if silent {
            // Without an answer the question is not part of the conversation. It can be sent once more with /again.
            self.unanswered = self.turns.pop();
            self.record.back();
        }
        self.record.rest();
        self.look_at_floor();
    }

    fn look_at_floor(&mut self) {
        if let Some(account) = self.payer.account.clone() {
            self.looks += 1;
            let look = self.looks;
            self.beside.push(Box::pin(async move {
                Beside::Floor { look, floor: account.floor(None).await.ok().map(Box::new) }
            }));
        }
    }

    fn beside(&mut self, beside: Beside) {
        match beside {
            Beside::Floor { look, floor: Some(floor) } if look == self.looks => {
                self.chat.balance = Some(floor.held_idr_micro + floor.free_idr_micro);
                self.chat.drawn = Some(blance_client::floor::Drawn::new(&floor, &self.chat.when.zone));
            }
            Beside::Key(Some(key)) => self.chat.key = Some(*key),
            Beside::Floor { .. } | Beside::Key(None) => {}
            Beside::Cost { number, at, answer, told } => {
                if number != self.number {
                    return;
                }
                if let Some(answer) = &answer {
                    self.record.settle_one(answer, &told.end());
                }
                if let Some(message) = self.chat.messages.get_mut(at) {
                    message.finish(&told);
                }
                self.chat.spent += told.cost.unwrap_or_default();
            }
        }
    }

    /// The most the next question can cost, reckoned here without asking anybody.
    fn estimate(&mut self) {
        self.chat.estimate = None;
        let text = self.chat.typed();
        let empty = text.trim().is_empty() && self.chat.files.is_empty();
        if empty || text.starts_with('/') || self.live.is_some() || !self.chat.choice.priced {
            return;
        }
        let earlier = self.turns.iter().flat_map(|turn| &turn.files);
        let size: usize = earlier.chain(&self.chat.files).map(|file| file.bytes.len()).sum();
        if size > LARGE {
            return;
        }
        let mut turns = self.turns.clone();
        turns.push(Turn::user(text).with(self.chat.files.clone()));
        let question = talk::question(&self.chat.choice, self.system.as_deref(), turns, None);
        let preview = Models::preview_offline(&question, &self.chat.choice.card);
        self.chat.estimate = preview.ok().map(|preview| preview.at_most);
    }
}

async fn asking(models: Models, question: Question) -> Result<Answer, Box<Lost>> {
    models.ask(&question).await
}

/// Colours for terminals that cannot show all of them.
fn lower(buffer: &mut Buffer, depth: Depth) {
    let lower = |colour: Color| match (colour, depth) {
        (Color::Rgb(r, g, b), Depth::Fixed256) => Color::Indexed(nearest_256(Rgb(r, g, b))),
        (_, Depth::Plain) => Color::Reset,
        (colour, _) => colour,
    };
    if depth == Depth::True {
        return;
    }
    for cell in &mut buffer.content {
        (cell.fg, cell.bg) = (lower(cell.fg), lower(cell.bg));
    }
}

/// Asks the terminal to put a text into its clipboard. It works from afar too; a terminal that does not know it does nothing.
fn copy(text: &str) -> Done {
    let code = format!("\u{1b}]52;c;{}\u{7}", data_encoding::BASE64.encode(text.as_bytes()));
    let mut out = std::io::stdout();
    out.write_all(code.as_bytes())?;
    Ok(out.flush()?)
}

/// The window was closed, `true` then, or the system goes down.
#[cfg(unix)]
async fn asked_to_end() -> bool {
    use tokio::signal::unix::{SignalKind, signal};
    let (Ok(mut end), Ok(mut gone)) = (signal(SignalKind::terminate()), signal(SignalKind::hangup())) else {
        return std::future::pending().await;
    };
    tokio::select! {
        _ = end.recv() => false,
        _ = gone.recv() => true,
    }
}

#[cfg(not(unix))]
async fn asked_to_end() -> bool {
    std::future::pending().await
}
