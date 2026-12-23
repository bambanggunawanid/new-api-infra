//! What a key or a typed command means.

use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui_textarea::Input;

use super::overlay::{Chosen, Overlay};
use super::state::Chat;

/// What the program has to do. Everything else a key does has happened in the state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wish {
    Nothing,
    Send(String),
    /// Stop the answer that is running.
    Stop,
    Quit,
    Do(Command),
    /// Give this to the clipboard of the terminal.
    Copy(String),
    Open(String),
}

/// A command that is typed with a slash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Model(Option<String>),
    /// Without a path it was typed by somebody who does not know it.
    File(Option<PathBuf>),
    New,
    History,
    Again,
    Edit,
    Save(Option<PathBuf>),
    Cost,
    Help,
    Quit,
    Unknown(String),
}

/// Reads a command. A question that begins with a path such as `/etc/hosts` is not one.
pub fn command(text: &str) -> Option<Command> {
    let rest = text.strip_prefix('/')?;
    let (name, value) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    if !name.chars().all(|c| c.is_ascii_lowercase()) || name.is_empty() || text.contains('\n') {
        return None;
    }
    let value = Some(value.trim()).filter(|value| !value.is_empty());
    // People drag files into a terminal, which adds quotes.
    let path = |text: &str| PathBuf::from(text.trim_matches(['"', '\'']).replace("\\ ", " "));
    Some(match (name, value) {
        ("model", value) => Command::Model(value.map(str::to_owned)),
        ("file", value) => Command::File(value.map(path)),
        ("new", None) => Command::New,
        ("history", None) => Command::History,
        ("again", None) => Command::Again,
        ("edit", None) => Command::Edit,
        ("save", value) => Command::Save(value.map(path)),
        ("cost", None) => Command::Cost,
        ("help", None) => Command::Help,
        ("quit" | "exit" | "q", None) => Command::Quit,
        _ => Command::Unknown(format!("/{name}")),
    })
}

impl Chat {
    pub fn press(&mut self, key: KeyEvent) -> Wish {
        self.note = None;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        if let (KeyCode::Char('c'), true) = (key.code, ctrl) {
            return if self.running.is_some() { Wish::Stop } else { Wish::Quit };
        }
        if let Some(overlay) = &mut self.overlay {
            return match overlay.press(key) {
                None => Wish::Nothing,
                Some(chosen) => {
                    self.overlay = None;
                    match chosen {
                        Chosen::Nothing => Wish::Nothing,
                        Chosen::Model(id) => Wish::Do(Command::Model(Some(id))),
                        Chosen::Conversation(id) => Wish::Open(id),
                    }
                }
            };
        }
        let one_line = self.input.lines().len() == 1;
        match key.code {
            KeyCode::Esc if self.running.is_some() => return Wish::Stop,
            KeyCode::Esc => self.top = None,
            KeyCode::Char('d') if ctrl && self.input.is_empty() => return Wish::Quit,
            KeyCode::Char('o') if ctrl => return Wish::Do(Command::Model(None)),
            KeyCode::Char('n') if ctrl => return Wish::Do(Command::New),
            KeyCode::Char('r') if ctrl => return Wish::Do(Command::History),
            KeyCode::Char('y') if ctrl => {
                return match self.last_code() {
                    Some(code) => Wish::Copy(code),
                    None => {
                        self.say("There is no code to copy yet.");
                        Wish::Nothing
                    }
                };
            }
            // As in every shell. The text area itself takes these for "undo" and "nothing".
            KeyCode::Char('u') if ctrl => {
                self.input.delete_line_by_head();
            }
            KeyCode::Char('z') if ctrl => {
                self.input.undo();
            }
            KeyCode::F(1) => self.overlay = Some(Overlay::Help),
            KeyCode::PageUp => self.scroll(-self.page()),
            KeyCode::PageDown => self.scroll(self.page()),
            // A wheel sends these keys in a full screen.
            KeyCode::Up if one_line => self.scroll(-1),
            KeyCode::Down if one_line => self.scroll(1),
            KeyCode::End if self.input.is_empty() || ctrl => self.top = None,
            KeyCode::Home if ctrl => self.scroll(isize::MIN),
            KeyCode::Char('j') if ctrl => self.input.insert_newline(),
            KeyCode::Enter if alt || key.modifiers.contains(KeyModifiers::SHIFT) => self.input.insert_newline(),
            KeyCode::Enter => return self.enter(),
            _ => {
                self.input.input(Input::from(key));
            }
        }
        Wish::Nothing
    }

    /// Text that was pasted is never sent by itself, whatever line breaks it has.
    pub fn paste(&mut self, text: &str) {
        if self.overlay.is_none() {
            self.input.insert_str(blance_markdown::clean(text));
        }
    }

    fn enter(&mut self) -> Wish {
        let text = self.typed().trim().to_owned();
        if let Some(command) = command(&text) {
            if let Command::Unknown(name) = &command {
                self.say(&format!("There is no command {name}. F1 shows them all."));
                return Wish::Nothing;
            }
            self.set_input("");
            return Wish::Do(command);
        }
        if text.is_empty() && self.files.is_empty() {
            return Wish::Nothing;
        }
        if self.running.is_some() {
            self.say("The answer is still being written. Esc stops it.");
            return Wish::Nothing;
        }
        Wish::Send(text)
    }

    pub fn say(&mut self, text: &str) {
        self.note = Some((crate::screen::paint::Ink::Near, text.to_owned()));
    }

    fn page(&self) -> isize {
        isize::try_from(self.seen.1.saturating_sub(2).max(1)).unwrap_or(1)
    }

    /// Moves the text. At its end it follows the answer again.
    fn scroll(&mut self, lines: isize) {
        let (all, room) = self.seen;
        let last = all.saturating_sub(room);
        let now = self.top.unwrap_or(last).min(last);
        let next = now.saturating_add_signed(lines);
        self.top = (next < last).then_some(next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_at_the_beginning_is_no_command() {
        assert_eq!(command("/etc/hosts is empty, why?"), None);
        assert_eq!(command("/model\nis a line"), None);
        assert_eq!(command("what is /new"), None);
        assert_eq!(command("/model claude-haiku-5-5"), Some(Command::Model(Some("claude-haiku-5-5".into()))));
        assert_eq!(command("/file '/tmp/a b.png'"), Some(Command::File(Some("/tmp/a b.png".into()))));
        assert_eq!(command("/file"), Some(Command::File(None)));
        assert_eq!(command("/q"), Some(Command::Quit));
    }
}
