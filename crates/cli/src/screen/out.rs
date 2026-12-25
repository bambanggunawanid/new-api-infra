use std::io::Write;

use blance_client::config::Theme as Wish;
use blance_tiles::cells::Depth;
use blance_tiles::colour::Theme;
use serde::Serialize;

use super::paint::{Ink, Paint};
use super::table::Table;
use super::term::Term;
use super::text::{cut, wrap};
use crate::fail::Done;

/// The two streams. What a program could read goes out, what is said to a person goes to the other one.
pub struct Out {
    stdout: Box<dyn Write + Send>,
    stderr: Box<dyn Write + Send>,
    pub term: Term,
    /// For standard output.
    pub paint: Paint,
    /// For standard error.
    pub paint_error: Paint,
    pub json: bool,
    pub quiet: bool,
    /// A line that will be replaced stands on the screen.
    passing: bool,
}

impl Out {
    pub fn new(
        stdout: Box<dyn Write + Send>,
        stderr: Box<dyn Write + Send>,
        term: &Term,
        json: bool,
        quiet: bool,
    ) -> Self {
        let paint = |seen: bool| Paint { depth: if seen { term.depth } else { Depth::Plain }, theme: term.theme };
        let (paint, paint_error) = (paint(term.output), paint(term.error));
        Self { stdout, stderr, term: term.clone(), paint, paint_error, json, quiet, passing: false }
    }

    /// What the customer wants, over what the terminal can.
    pub fn wish(&mut self, wish: Wish) {
        for paint in [&mut self.paint, &mut self.paint_error] {
            match wish {
                Wish::Auto => {}
                Wish::Light => paint.theme = Theme::Light,
                Wish::Dark => paint.theme = Theme::Dark,
                Wish::None => paint.depth = Depth::Plain,
            }
        }
    }

    pub const fn colours(&self) -> Paint {
        self.paint
    }

    /// The width for lists. `None`: nobody looks, so nothing is cut.
    pub fn width(&self) -> Option<usize> {
        self.term.output.then_some(self.term.width)
    }

    /// Exactly this text on standard output.
    pub fn raw(&mut self, text: &str) -> Done {
        if !text.is_empty() {
            self.clear()?;
        }
        self.stdout.write_all(text.as_bytes())?;
        Ok(self.stdout.flush()?)
    }

    /// A line on standard output, cut to the terminal by nobody but the terminal.
    pub fn line(&mut self, text: &str) -> Done {
        self.raw(&format!("{text}\n"))
    }

    pub fn lines<S: AsRef<str>>(&mut self, lines: &[S]) -> Done {
        let mut all = String::new();
        for line in lines {
            all.push_str(line.as_ref());
            all.push('\n');
        }
        self.raw(&all)
    }

    /// A sentence of the answer on standard output, broken at the width of the terminal.
    pub fn sentence(&mut self, ink: Ink, text: &str) -> Done {
        let lines = wrap(text, self.width().unwrap_or(usize::MAX));
        let painted: Vec<String> = lines.iter().map(|line| self.paint.ink(ink, line)).collect();
        self.lines(&painted)
    }

    /// A sentence with parts in different inks. On a narrow terminal it is broken between words and loses them.
    pub fn rich(&mut self, parts: &[(Ink, &str)]) -> Done {
        let whole: String = parts.iter().map(|(_, text)| *text).collect();
        if self.width().is_some_and(|most| super::text::width(&whole) > most) {
            return self.sentence(Ink::Usual, &whole);
        }
        let painted: String = parts.iter().map(|(ink, text)| self.paint.ink(*ink, text)).collect();
        self.line(&painted)
    }

    pub fn table(&mut self, table: &Table) -> Done {
        let lines = table.lines(self.paint, self.width());
        self.lines(&lines)
    }

    /// One object on one line.
    pub fn as_json<T: Serialize>(&mut self, value: &T) -> Done {
        let text = serde_json::to_string(value).map_err(std::io::Error::other)?;
        self.line(&text)
    }

    /// Says something to a person: not with `--quiet`, and not with `--json`.
    pub fn say(&mut self, text: &str) -> Done {
        self.say_in(Ink::Usual, text)
    }

    pub fn say_in(&mut self, ink: Ink, text: &str) -> Done {
        if self.quiet || self.json {
            return Ok(());
        }
        self.tell(ink, text)
    }

    /// Something that must be known even with `--quiet`, for example that a file was not sent.
    pub fn warn(&mut self, text: &str) -> Done {
        if self.json { Ok(()) } else { self.tell(Ink::Near, text) }
    }

    fn tell(&mut self, ink: Ink, text: &str) -> Done {
        self.clear()?;
        let most = if self.term.error { self.term.width } else { usize::MAX };
        for line in wrap(text, most) {
            writeln!(self.stderr, "{}", self.paint_error.ink(ink, &line))?;
        }
        Ok(self.stderr.flush()?)
    }

    /// Already coloured lines for a person, for example a change to a file.
    pub fn say_lines(&mut self, lines: &[String]) -> Done {
        self.clear()?;
        for line in lines {
            writeln!(self.stderr, "{line}")?;
        }
        Ok(self.stderr.flush()?)
    }

    /// The text before a place to type. It is shown whatever was chosen, because the program waits.
    pub fn prompt(&mut self, text: &str) -> Done {
        self.clear()?;
        write!(self.stderr, "{text}")?;
        Ok(self.stderr.flush()?)
    }

    /// A line that is replaced by whatever is written next. Only a person at a terminal sees it. Without a text it goes
    /// away, and nothing else does: the cursor may stand behind words that somebody has paid for.
    pub fn passing(&mut self, text: &str) -> Done {
        self.clear()?;
        if text.is_empty() || self.quiet || self.json || !self.term.error || self.term.dumb {
            return Ok(());
        }
        let text = self.paint_error.ink(Ink::Quiet, &cut(text, self.term.width.saturating_sub(1)));
        write!(self.stderr, "{text}")?;
        self.passing = true;
        Ok(self.stderr.flush()?)
    }

    fn clear(&mut self) -> Done {
        if std::mem::take(&mut self.passing) {
            write!(self.stderr, "\r\u{1b}[K")?;
            self.stderr.flush()?;
        }
        Ok(())
    }

    /// A line to copy into a shell: on a line of its own, and never broken.
    pub fn copy(&mut self, command: &str) -> Done {
        if self.quiet || self.json {
            return Ok(());
        }
        let line = format!("  {}", self.paint_error.ink(Ink::Copy, command));
        self.say_lines(&[line])
    }

    /// Two lines: what happened, what to do.
    pub fn error(&mut self, what: &str, todo: Option<&str>, request: Option<&str>) -> Done {
        self.clear()?;
        let most = if self.term.error { self.term.width } else { usize::MAX };
        let head = self.paint_error.ink(Ink::Stop, "Error:");
        for (at, line) in wrap(&format!("Error: {what}"), most).into_iter().enumerate() {
            let line = if at == 0 { line.replacen("Error:", &head, 1) } else { line };
            writeln!(self.stderr, "{line}")?;
        }
        for line in todo.into_iter().flat_map(|todo| wrap(todo, most)) {
            writeln!(self.stderr, "{line}")?;
        }
        if let Some(request) = request {
            let line = format!("For support: {request}");
            writeln!(self.stderr, "{}", self.paint_error.ink(Ink::Quiet, &line))?;
        }
        Ok(self.stderr.flush()?)
    }

    pub fn error_json<T: Serialize>(&mut self, value: &T) -> Done {
        self.clear()?;
        let text = serde_json::to_string(value).map_err(std::io::Error::other)?;
        writeln!(self.stderr, "{text}")?;
        Ok(self.stderr.flush()?)
    }

    /// What the parser says about arguments, with our word at the beginning.
    pub fn wrong_arguments(&mut self, text: &str) -> Done {
        let text = text.replacen("error: ", "Error: ", 1);
        write!(self.stderr, "{text}")?;
        Ok(self.stderr.flush()?)
    }
}
