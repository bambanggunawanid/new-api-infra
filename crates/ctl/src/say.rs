use std::cell::RefCell;
use std::io::{BufRead as _, IsTerminal as _, Write as _};
use std::rc::Rc;

/// Talks to the person at the terminal, or to the journal of the unit that runs this program.
pub trait Say {
    fn line(&self, text: &str);

    /// Whether somebody is looking. A timer that has nothing to report stays silent.
    fn watched(&self) -> bool;

    /// Asks a question and reads one line. `None` when nobody can answer.
    fn ask(&self, question: &str) -> Option<String>;
}

/// Prints to the terminal.
#[derive(Clone, Copy, Debug, Default)]
pub struct Terminal;

impl Say for Terminal {
    fn watched(&self) -> bool {
        std::io::stdout().is_terminal()
    }

    fn line(&self, text: &str) {
        // A closed pipe (`blancectl status | head`) is no reason to stop in the middle of a deploy.
        let _ = writeln!(std::io::stdout(), "{text}");
    }

    fn ask(&self, question: &str) -> Option<String> {
        let _ = write!(std::io::stdout(), "{question} ");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        let count = std::io::stdin().lock().read_line(&mut line).ok()?;
        (count > 0).then(|| line.trim().to_owned())
    }
}

/// Keeps every line, for tests.
#[derive(Clone, Debug, Default)]
pub struct Kept {
    lines: Rc<RefCell<Vec<String>>>,
    answers: Rc<RefCell<Vec<String>>>,
}

impl Kept {
    pub fn answering(answer: &str) -> Self {
        let kept = Self::default();
        kept.answers.borrow_mut().push(answer.to_owned());
        kept
    }

    pub fn text(&self) -> String {
        self.lines.borrow().join("\n")
    }
}

impl Say for Kept {
    fn watched(&self) -> bool {
        true
    }

    fn line(&self, text: &str) {
        self.lines.borrow_mut().push(text.to_owned());
    }

    fn ask(&self, question: &str) -> Option<String> {
        self.line(question);
        self.answers.borrow_mut().pop()
    }
}
