//! What the half beside a form shows: `templates/auth/side.html`.

use serde::Serialize;

/// The example key belongs to the pages where people arrive. Every other page shows what it is about.
#[derive(Default, Serialize)]
#[serde(tag = "is", rename_all = "lowercase")]
pub(crate) enum Side {
    /// A key with its cap, for people who have none yet.
    #[default]
    Example,
    /// The balance of whoever is signed in.
    Own,
    /// How far a task has come.
    Steps { tile: u32, steps: Vec<Step> },
    /// Nothing goes on here.
    Stopped,
    /// It is done.
    Done { tile: u32 },
}

#[derive(Serialize)]
pub(crate) struct Step {
    words: &'static str,
    how: How,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum How {
    Laid,
    Now,
    Bare,
    Stopped,
}

/// The pattern of the example key: the key that a sign-up leads to.
const SIGN_UP: u32 = 0;
/// Another one for everything about signing in.
const SIGN_IN: u32 = 1;

impl Side {
    fn steps<const N: usize>(tile: u32, words: [&'static str; N], now: usize, at: How) -> Self {
        let how = |n: usize| match n.cmp(&now) {
            std::cmp::Ordering::Less => How::Laid,
            std::cmp::Ordering::Equal => at,
            std::cmp::Ordering::Greater => How::Bare,
        };
        Self::Steps {
            tile,
            steps: words.into_iter().enumerate().map(|(n, words)| Step { words, how: how(n) }).collect(),
        }
    }

    /// The code from the mail, on the way to an account. `works`: whether it can still be right.
    pub fn sign_up(works: bool) -> Self {
        let at = if works { How::Now } else { How::Stopped };
        Self::steps(SIGN_UP, ["Your details", "The code", "Your first key"], 1, at)
    }

    /// The code after the password.
    pub fn second_factor() -> Self {
        Self::steps(SIGN_IN, ["Your password", "Your code"], 1, How::Now)
    }

    /// `now` counts from 0: the address, the link in the mail, the new password.
    pub fn reset(now: usize) -> Self {
        Self::steps(SIGN_IN, ["Your address", "The link", "A new password"], now, How::Now)
    }

    /// A link that does nothing any more.
    pub fn dead_link() -> Self {
        Self::steps(SIGN_IN, ["Your address", "The link", "A new password"], 1, How::Stopped)
    }

    /// The first password of an account that was made by us.
    pub fn first_password() -> Self {
        Self::steps(SIGN_UP, ["Your account", "Your password", "Your first key"], 1, How::Now)
    }

    /// Something that a mail warned of is stopped first, then a new password follows.
    pub fn rescue(first: &'static str) -> Self {
        Self::steps(SIGN_IN, [first, "A new password"], 0, How::Now)
    }

    /// A program was let in.
    pub fn done() -> Self {
        Self::Done { tile: SIGN_IN }
    }
}
