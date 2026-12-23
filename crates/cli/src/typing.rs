//! Standard input of the finished program: lines, hidden lines, and text that was pasted.

use std::any::Any;
use std::io::{self, BufRead, IsTerminal, Read};

use crate::world::Input;

/// The real one.
pub struct Stdin;

/// In the place of an input that another thread is reading.
pub struct Gone;

/// Longer lines are not typed by anybody.
const LONGEST_LINE: u64 = 4 * 1024 * 1024;

/// What a terminal puts around pasted text when it was asked to.
const BEGIN: &str = "\u{1b}[200~";
const END: &str = "\u{1b}[201~";

impl Input for Gone {
    fn line(&mut self) -> io::Result<Option<String>> {
        Ok(None)
    }

    fn secret(&mut self) -> io::Result<Option<String>> {
        Ok(None)
    }

    fn all(&mut self, _: u64) -> io::Result<Vec<u8>> {
        Ok(Vec::new())
    }
}

impl Input for Stdin {
    fn line(&mut self) -> io::Result<Option<String>> {
        let mut raw = Vec::new();
        io::stdin().lock().take(LONGEST_LINE).read_until(b'\n', &mut raw)?;
        if raw.is_empty() {
            return Ok(None);
        }
        let text = String::from_utf8_lossy(&raw);
        Ok(Some(text.trim_end_matches(['\n', '\r']).to_owned()))
    }

    fn question(&mut self) -> io::Result<Option<String>> {
        let Some(mut text) = self.line()? else { return Ok(None) };
        if !io::stdin().is_terminal() {
            return Ok(Some(text));
        }
        // Old terminals do not mark what is pasted. Lines that are there at once were not typed one after the other.
        while (is_open(&text) || more_is_waiting()) && (text.len() as u64) < LONGEST_LINE {
            let Some(next) = self.line()? else { break };
            text.push('\n');
            text.push_str(&next);
        }
        Ok(Some(text.replace(BEGIN, "").replace(END, "")))
    }

    fn mark_pasted(&self) -> Option<Box<dyn Any + Send>> {
        marks::Marks::on().map(|marks| Box::new(marks) as Box<dyn Any + Send>)
    }

    fn secret(&mut self) -> io::Result<Option<String>> {
        if !io::stdin().is_terminal() {
            return self.line();
        }
        let _raw = RawMode::on()?;
        hidden_line()
    }

    fn all(&mut self, most: u64) -> io::Result<Vec<u8>> {
        let mut raw = Vec::new();
        io::stdin().lock().take(most + 1).read_to_end(&mut raw)?;
        if raw.len() as u64 > most { Err(io::ErrorKind::FileTooLarge.into()) } else { Ok(raw) }
    }
}

/// Pasted text has begun and not ended yet.
fn is_open(text: &str) -> bool {
    text.rfind(BEGIN).is_some_and(|begin| text.rfind(END).is_none_or(|end| end < begin))
}

#[cfg(unix)]
fn more_is_waiting() -> bool {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let stdin = io::stdin();
    let mut wanted = [PollFd::new(&stdin, PollFlags::IN)];
    // Long enough for a terminal over a network, too short to be noticed.
    let moment = Timespec { tv_sec: 0, tv_nsec: 30_000_000 };
    poll(&mut wanted, Some(&moment)).is_ok_and(|ready| ready > 0)
}

/// Windows cannot tell. A line can end with `\` there, as everywhere.
#[cfg(not(unix))]
fn more_is_waiting() -> bool {
    false
}

#[cfg(unix)]
mod marks {
    use std::io::{self, Write};

    use rustix::termios::{LocalModes, OptionalActions, Termios, tcgetattr, tcsetattr};

    /// While it lives, the terminal marks pasted text, and the marks are not written on the screen as `^[[200~`.
    pub struct Marks(Termios);

    impl Marks {
        pub fn on() -> Option<Self> {
            let before = tcgetattr(io::stdin()).ok()?;
            let mut now = before.clone();
            now.local_modes.remove(LocalModes::ECHOCTL);
            tcsetattr(io::stdin(), OptionalActions::Now, &now).ok()?;
            tell("\u{1b}[?2004h");
            Some(Self(before))
        }
    }

    impl Drop for Marks {
        fn drop(&mut self) {
            tell("\u{1b}[?2004l");
            let _ = tcsetattr(io::stdin(), OptionalActions::Now, &self.0);
        }
    }

    fn tell(code: &str) {
        let mut out = io::stderr();
        let _ = out.write_all(code.as_bytes()).and_then(|()| out.flush());
    }
}

#[cfg(not(unix))]
mod marks {
    pub struct Marks;

    impl Marks {
        pub fn on() -> Option<Self> {
            None
        }
    }
}

/// Gives the terminal back in every case.
struct RawMode;

impl RawMode {
    fn on() -> io::Result<Self> {
        crossterm::terminal::enable_raw_mode()?;
        Ok(Self)
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        let _ = crossterm::terminal::disable_raw_mode();
    }
}

fn hidden_line() -> io::Result<Option<String>> {
    use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers, read};
    let mut text = String::new();
    loop {
        match read()? {
            Event::Key(key) if key.kind == KeyEventKind::Release => {}
            Event::Key(key) => match key.code {
                KeyCode::Enter => return Ok(Some(text)),
                // Without the usual mode of the terminal this is a key like any other, but it still means: stop.
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => return Ok(None),
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => text.clear(),
                KeyCode::Char(c) => text.push(c),
                KeyCode::Backspace => {
                    text.pop();
                }
                _ => {}
            },
            Event::Paste(pasted) => text.push_str(&pasted),
            _ => {}
        }
        if text.len() > 4096 {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_paste_is_open_until_its_end_mark() {
        for (text, open) in [
            ("typed", false),
            ("a \u{1b}[200~first", true),
            ("\u{1b}[200~first\nsecond\u{1b}[201~", false),
            ("\u{1b}[200~a\u{1b}[201~ and \u{1b}[200~b", true),
        ] {
            assert_eq!(is_open(text), open, "{text:?}");
        }
    }
}
