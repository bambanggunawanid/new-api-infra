//! The page that waits for a code from a mail: how far the mail has come, and what helps when the code cannot work.

use blance_accounts::people::LetterState;
use blance_common::{Ms, Secret};

use super::clock;
use super::say::Act;
use super::second::{CodePage, Repair, Resend, Says};
use crate::base::Front;

/// Where such a code stands.
#[derive(Clone, Copy)]
pub(super) struct MailCode {
    pub letter: LetterState,
    pub tries_left: u32,
    pub until: Ms,
    /// `None`: no more mails.
    pub again_at: Option<Ms>,
}

/// What both pages with such a code say.
pub(super) struct Letter<'a> {
    pub to: &'a Secret<String>,
    pub state: MailCode,
    /// Where a new code is asked for.
    pub resend: &'static str,
    /// The page where another address is typed.
    pub other: &'static str,
}

impl Letter<'_> {
    /// Whether the code in the newest mail can still be right.
    pub fn works(&self, front: &Front) -> bool {
        self.state.until > front.web().store.now()
            && self.state.tries_left > 0
            && self.state.letter != LetterState::Refused
    }

    /// Puts its sentences, and the ways to another code, into the page. `is_new`: nobody has typed anything yet.
    pub fn onto(self, front: &Front, page: CodePage, is_new: bool) -> CodePage {
        let now = front.web().store.now();
        let wait = self.state.again_at.map(|at| if at > now { at.since(now).as_millis() } else { 0 });
        let wait = wait.map(|wait| u64::try_from(wait).unwrap_or(u64::MAX));
        let resend = |hint| {
            wait.map(|after| Resend {
                action: self.resend,
                from: self.state.again_at.filter(|_| after > 0).map(clock),
                // A second more, so that nobody is early.
                after: after.saturating_add(1_000),
                hint,
            })
        };
        let says = |words: String, to: &str| Says { words, to: breakable(to) };
        let to = self.to.expose().as_str();
        let other = || Some(Act::new(self.other, "Use another address"));

        if self.state.letter == LetterState::Refused {
            return CodePage {
                head: "This address takes no mail".to_owned(),
                says: says("The mail server there refused our mail.".to_owned(), to),
                repair: Some(Repair { act: other() }),
                ..page
            };
        }
        let dead = if self.state.tries_left == 0 {
            Some(("This code no longer works", "Five wrong codes were typed."))
        } else {
            (self.state.until <= now).then_some(("This code is too old", "A code works for 15 minutes."))
        };
        if let Some((head, words)) = dead {
            let Some(resend) = resend(None) else {
                return CodePage {
                    head: head.to_owned(),
                    says: says("We cannot send another code to this address now.".to_owned(), to),
                    repair: Some(Repair { act: other() }),
                    ..page
                };
            };
            // Nothing can be typed here, so the page may look again by itself when the button works.
            let refresh = resend.from.is_some().then_some(resend.after / 1_000);
            return CodePage {
                head: head.to_owned(),
                says: says(format!("{words} We can send you a new one."), to),
                repair: Some(Repair { act: None }),
                resend: Some(resend),
                other: other(),
                refresh,
                ..page
            };
        }
        let (words, hint) = match self.state.letter {
            LetterState::Sent => (
                format!("We sent a 6-digit code. It works until {}.", clock(self.state.until)),
                Some("Nothing there? Look into your spam folder. The newest code counts."),
            ),
            LetterState::Waiting => ("The mail has not gone out yet. We are still trying.".to_owned(), None),
            _ => ("Sending a 6-digit code.".to_owned(), None),
        };
        CodePage {
            says: says(words, to),
            resend: resend(hint),
            other: other(),
            refresh: (is_new && self.state.letter == LetterState::Sending).then_some(3),
            ..page
        }
    }
}

/// A long address breaks before its @ and after its dots, never inside a word.
fn breakable(address: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    for letter in address.chars() {
        if letter == '@' {
            out.push(String::new());
        }
        if let Some(last) = out.last_mut() {
            last.push(letter);
        }
        if letter == '.' {
            out.push(String::new());
        }
    }
    out.retain(|piece| !piece.is_empty());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_breaks_where_people_would_break_it() {
        assert_eq!(breakable("a.b@example.com"), ["a.", "b", "@example.", "com"]);
        assert_eq!(breakable("").len(), 0);
    }
}
