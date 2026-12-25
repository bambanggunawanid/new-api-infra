//! An engine without a server: believable data and answers that arrive like real ones. Used by the tests, the pictures
//! and `blance-desktop --demo`.
//!
//! [`Demo`] is a plain machine: it takes a command at a time and says what is due at a time. [`drive`] lets it run on
//! any clock, a real one in the app and a virtual one in tests.
//!
//! A question can ask for trouble: `demo balance`, `demo cap`, `demo busy`, `demo broken`, `demo long`. The words
//! `demo offline`, `demo online` and `demo signed out` change the connection and the sign-in.

mod account;
mod answers;
pub mod sample;
mod writing;

use std::collections::VecDeque;
use std::future::Future;
use std::pin::pin;
use std::time::Duration;

use blance_common::Ms;
use blance_money::Micros;
use blance_shapes::{Key, RequestRow};
use futures_util::future::{Either, select};

use super::{Command, Event, Inside, Joiner};
use crate::model::{Conversation, FileKind, FileRef, FileTrouble, Found, MAX_FILE, find_all, kind_of};
use writing::Writing;

/// Longest answer the demo allows without a preset, in tokens.
const LONGEST: u64 = 2_500;

/// The machine behind the demo. Time is the time since it was made.
pub struct Demo {
    started: Ms,
    out: VecDeque<(Duration, Event)>,
    joiner: Joiner,
    writing: Vec<Writing>,
    conversations: Vec<Conversation>,
    keys: Vec<Key>,
    requests: Vec<RequestRow>,
    balance: Micros,
    signed_in: bool,
    made: u32,
}

impl Demo {
    /// A demo whose clock shows `started` now.
    pub fn new(started: Ms) -> Self {
        let mut demo = Self {
            started,
            out: VecDeque::new(),
            joiner: Joiner::new(),
            writing: Vec::new(),
            conversations: sample::conversations(started),
            keys: sample::keys(started),
            requests: sample::requests(started),
            balance: sample::BALANCE,
            signed_in: true,
            made: 0,
        };
        demo.now(Event::Ready(Box::new(sample::start(started))));
        demo.now(Event::Site("https://blance.example".to_owned()));
        demo.now(Event::Models(sample::models()));
        demo.greet(Duration::ZERO);
        demo
    }

    /// The same with a long history, to measure the app with it.
    pub fn crowded(started: Ms, conversations: usize) -> Self {
        let mut demo = Self::new(started);
        let first = demo.out.iter_mut().find_map(|(_, event)| match event {
            Event::Ready(start) => Some(start),
            _ => None,
        });
        if let Some(start) = first {
            start.conversations.extend((0..conversations).map(|n| sample::old(n, started)));
        }
        demo
    }

    /// The same without a sign-in, for the first start.
    pub fn first_start(started: Ms) -> Self {
        let mut demo = Self::new(started);
        demo.out.clear();
        demo.conversations.clear();
        demo.signed_in = false;
        demo.now(Event::Ready(Box::new(super::Start {
            folder: ("~/.local/share/blance".to_owned(), 0),
            ..super::Start::default()
        })));
        demo.now(Event::Site("https://blance.example".to_owned()));
        demo.now(Event::Models(sample::models()));
        demo.now(Event::Session(crate::model::Session::SignedOut));
        demo
    }

    fn now(&mut self, event: Event) {
        self.at(Duration::ZERO, event);
    }

    /// Puts an event into the queue, behind everything that is due no later.
    fn at(&mut self, at: Duration, event: Event) {
        let place = self.out.iter().position(|(due, _)| *due > at).unwrap_or(self.out.len());
        self.out.insert(place, (at, event));
    }

    fn clock(&self, now: Duration) -> Ms {
        self.started.plus(now)
    }

    /// Takes one command.
    pub fn command(&mut self, now: Duration, command: Command) {
        let soon = now + Duration::from_millis(180);
        match command {
            Command::Load(id) => {
                let found = self.conversations.iter().find(|c| c.id == id);
                let messages = found.map(|c| c.messages().to_vec()).unwrap_or_default();
                self.at(now, Event::Loaded { conversation: id, messages, read_only: false });
            }
            Command::Watch(visible) => self.joiner.watch(visible),
            Command::Count { place, revision, ask } => {
                let most = writing::most(&ask);
                self.at(now + Duration::from_millis(90), Event::Counted { place, revision, most });
            }
            Command::Send(ask) => self.send(now, *ask),
            Command::Stop { answer, .. } => self.stop(now, &answer),
            Command::FindCost { conversation, answer } => {
                let receipt = sample::receipt("req_demoFoundLater01", 212, 1_204, 96, 2_100);
                self.at(now + Duration::from_millis(900), Event::Cost { conversation, answer, receipt });
            }
            Command::Search(words) => {
                let hits = self.search(&words);
                self.at(now + Duration::from_millis(60), Event::Found { words, hits });
            }
            Command::AttachPaths { place, paths } => {
                for path in paths {
                    let event = match read(&path) {
                        Ok(file) => Event::Attached { place: place.clone(), file },
                        Err(trouble) => Event::NotAttached { place: place.clone(), trouble },
                    };
                    self.at(now, event);
                }
            }
            Command::AttachBytes { place, name, mime, bytes } => {
                let file = FileRef { sha256: format!("demo-{name}"), name, bytes: bytes.len() as u64, mime };
                self.at(now, Event::Attached { place, file });
            }
            Command::Delete(id) => self.conversations.retain(|c| c.id != id),
            Command::DeleteAll => self.conversations.clear(),
            Command::Export { to, .. } => {
                self.at(soon, Event::Exported { path: to.display().to_string() });
            }
            Command::SignIn { .. }
            | Command::CancelSignIn
            | Command::SignOut
            | Command::Refresh
            | Command::MakeKey { .. }
            | Command::SetCap { .. }
            | Command::Pause { .. } => self.account(now, soon, command),
            // The demo writes nothing to the disk.
            Command::Keep(_)
            | Command::KeepDraft { .. }
            | Command::KeepSettings(_)
            | Command::KeepPresets(_)
            | Command::Quit => {}
        }
    }

    /// Everything that is due by now, in order.
    pub fn due(&mut self, now: Duration) -> Vec<Event> {
        self.write(now);
        for (conversation, answer, piece) in self.joiner.due(now) {
            self.at(now, Event::Text { conversation, answer, piece });
        }
        let ready = self.out.partition_point(|(due, _)| *due <= now);
        self.out.drain(..ready).map(|(_, event)| event).collect()
    }

    /// When something will be due. `None`: only a command can change anything.
    pub fn next(&self) -> Option<Duration> {
        let queued = self.out.front().map(|(due, _)| *due);
        [queued, self.joiner.next(), self.next_word()].into_iter().flatten().min()
    }

    fn search(&self, words: &str) -> Vec<Found> {
        self.conversations
            .iter()
            .filter_map(|c| {
                let (text, hit) =
                    c.messages().iter().find_map(|m| Some((m.text(), find_all(m.text(), words).first()?.clone())))?;
                Some(Found { conversation: c.id.clone(), snippet: snippet(text, &hit) })
            })
            .collect()
    }
}

/// Some words before and after a hit, on one line.
pub fn snippet(text: &str, hit: &std::ops::Range<usize>) -> String {
    const AROUND: usize = 36;
    let from = text[..hit.start].char_indices().rev().take(AROUND).last().map_or(hit.start, |c| c.0);
    let to = text[hit.end..].char_indices().nth(AROUND).map_or(text.len(), |c| hit.end + c.0);
    // Whole words, unless there is no space to cut at.
    let from = if from == 0 { 0 } else { text[from..hit.start].find(' ').map_or(from, |at| from + at + 1) };
    let to = if to == text.len() { to } else { text[hit.end..to].rfind(' ').map_or(to, |at| hit.end + at) };
    let middle = text[from..to].split_whitespace().collect::<Vec<_>>().join(" ");
    let (before, after) = (if from > 0 { "\u{2026}" } else { "" }, if to < text.len() { "\u{2026}" } else { "" });
    format!("{before}{middle}{after}")
}

fn read(path: &std::path::Path) -> Result<FileRef, FileTrouble> {
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let kind = kind_of(&name).ok_or_else(|| FileTrouble::Kind(name.clone()))?;
    let bytes = std::fs::metadata(path).map_err(|_| FileTrouble::Unreadable(name.clone()))?.len();
    if bytes > MAX_FILE {
        return Err(FileTrouble::TooLarge(name));
    }
    let mime = match kind {
        FileKind::Image => "image/png",
        FileKind::Pdf => "application/pdf",
        FileKind::Text => "text/plain",
    };
    Ok(FileRef { sha256: format!("demo-{}", path.display()), name, bytes, mime: mime.to_owned() })
}

/// Lets a demo run until the window is gone. `now` is the time since the demo was made, `sleep` waits on the same
/// clock.
pub async fn drive<S, F>(mut demo: Demo, inside: Inside, now: impl Fn() -> Duration, sleep: S)
where
    S: Fn(Duration) -> F,
    F: Future<Output = ()>,
{
    loop {
        for event in demo.due(now()) {
            if inside.events.send(event).await.is_err() {
                return;
            }
        }
        let command = match demo.next() {
            None => inside.commands.recv().await,
            Some(next) => {
                let wait = next.saturating_sub(now());
                match select(pin!(inside.commands.recv()), pin!(sleep(wait))).await {
                    Either::Left((command, _)) => command,
                    Either::Right(_) => continue,
                }
            }
        };
        match command {
            Ok(Command::Quit) | Err(_) => return,
            Ok(command) => demo.command(now(), command),
        }
    }
}

/// Starts a demo on a thread of its own with the real clock.
pub fn spawn(demo: Demo, inside: Inside) -> std::io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new().name("engine".to_owned()).spawn(move || {
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_time().build() else { return };
        let start = std::time::Instant::now();
        runtime.block_on(drive(demo, inside, || start.elapsed(), tokio::time::sleep));
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snippet_stays_on_one_line_and_cuts_between_characters() {
        let text = "Pertama \u{1f642}\u{1f642}\nkedua retry ketiga";
        let hit = find_all(text, "retry")[0].clone();
        assert_eq!(snippet(text, &hit), "Pertama \u{1f642}\u{1f642} kedua retry ketiga");
        let long = format!("{}retry{}", "\u{1f642}".repeat(80), "x".repeat(80));
        let hit = find_all(&long, "retry")[0].clone();
        assert!(snippet(&long, &hit).starts_with('\u{2026}') && snippet(&long, &hit).ends_with('\u{2026}'));
    }
}
