//! Pages that say one thing.

use serde::Serialize;

use super::side::Side;
use super::support;
use crate::base::{Answer, Front, Shell};

/// The data of `say.html`.
#[derive(Default, Serialize)]
pub(crate) struct Say {
    pub door: &'static str,
    pub head: &'static str,
    pub side: Side,
    pub says: Vec<String>,
    pub post: Option<Post>,
    pub act: Option<Act>,
    pub other: Option<Act>,
}

/// A button that does something.
#[derive(Serialize)]
pub(crate) struct Post {
    pub action: &'static str,
    pub words: &'static str,
    /// Names the link from the mail that the form belongs to.
    pub link: String,
}

/// A link.
#[derive(Serialize)]
pub(crate) struct Act {
    pub href: String,
    pub words: &'static str,
}

impl Act {
    pub fn new(href: impl Into<String>, words: &'static str) -> Self {
        Self { href: href.into(), words }
    }

    /// Writes to support. `None` when there is no address.
    pub fn support(front: &Front, words: &'static str) -> Option<Self> {
        support(front).map(|address| Self { href: format!("mailto:{address}"), words })
    }
}

impl Say {
    pub async fn show(self, shell: Shell) -> Answer {
        shell.show("web/auth/say.html", self).await
    }
}

/// A link from a mail that was used, is too old, or was replaced by a newer one.
pub(super) fn dead_link(front: &Front, mail_on: bool) -> Say {
    Say {
        door: "login",
        head: "This link no longer works",
        side: Side::dead_link(),
        says: vec!["Each link works once and only for a while, and a newer one replaces it.".to_owned()],
        act: if mail_on {
            Some(Act::new("/forgot", "Get a new link"))
        } else {
            Act::support(front, "Write to support")
        },
        other: Some(Act::new("/login", "Sign in")),
        ..Say::default()
    }
}
