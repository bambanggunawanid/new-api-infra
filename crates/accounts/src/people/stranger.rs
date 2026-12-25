//! A visitor who is not signed in. The cookie `__Host-pre` holds a random name, which protects the forms before sign-in,
//! and the secret of whatever this browser has begun: a sign-up, a sign-in that waits for its code, or an opened link. Each
//! kind has a place of its own, so a link that is opened in another tab does not end a sign-up.

use std::time::Duration;

use blance_common::{Secret, random_base62};
use http::HeaderMap;

use super::cookie::{self, SetCookie};

const HOUR: Duration = Duration::from_secs(3_600);
const NAME: usize = 22;
/// 43 characters: 256 bits.
pub(crate) const SECRET: usize = 43;

/// What a browser has begun.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Begun {
    SignUp,
    /// The password was right, the code is missing.
    SignIn,
    /// Opened a link to choose a password.
    Reset,
    /// Opened the link that brings back the old address.
    Undo,
    /// Opened the link that keeps two-factor sign-in.
    KeepCode,
}

impl Begun {
    const ALL: [(Self, &'static str); 5] =
        [(Self::SignUp, "s"), (Self::SignIn, "c"), (Self::Reset, "r"), (Self::Undo, "u"), (Self::KeepCode, "k")];
}

/// The visitor of one request.
#[derive(Clone, Debug)]
pub struct Stranger {
    name: String,
    /// At most one of each kind.
    begun: Vec<(Begun, Secret<String>)>,
}

impl Stranger {
    /// Reads the cookie, or makes a new name.
    pub fn read(headers: &HeaderMap) -> Self {
        cookie::read(headers, cookie::STRANGER)
            .and_then(Self::parse)
            .unwrap_or_else(|| Self { name: random_base62(NAME), begun: Vec::new() })
    }

    fn parse(value: &str) -> Option<Self> {
        let is_random =
            |text: &str, length: usize| text.len() == length && text.bytes().all(|b| b.is_ascii_alphanumeric());
        let mut parts = value.split('.');
        let name = parts.next().filter(|name| is_random(name, NAME))?.to_owned();
        let mut begun: Vec<(Begun, Secret<String>)> = Vec::new();
        while let Some(letter) = parts.next() {
            let (kind, _) = Begun::ALL.into_iter().find(|(_, own)| *own == letter)?;
            let secret = parts.next().filter(|secret| is_random(secret, SECRET))?;
            if begun.iter().any(|(own, _)| *own == kind) {
                return None;
            }
            begun.push((kind, Secret::new(secret.to_owned())));
        }
        Some(Self { name, begun })
    }

    /// Whose the form token is. Never the name of a session.
    pub(crate) fn owner(&self) -> String {
        format!("stranger|{}", self.name)
    }

    /// The secret of something that was begun, if it is of this kind.
    pub(crate) fn secret(&self, kind: Begun) -> Option<&Secret<String>> {
        self.begun.iter().find(|(own, _)| *own == kind).map(|(_, secret)| secret)
    }

    /// Whether this browser has begun something of this kind.
    pub fn has_begun(&self, kind: Begun) -> bool {
        self.secret(kind).is_some()
    }

    /// The cookie for a page with a form. Every page sets it again: a form has to work for an hour after it was opened, and
    /// not only for an hour after the first visit.
    pub fn set_cookie(&self) -> SetCookie {
        let begun = self.begun.iter().filter_map(|(kind, secret)| {
            let (_, letter) = Begun::ALL.into_iter().find(|(own, _)| own == kind)?;
            Some(format!(".{letter}.{}", secret.expose()))
        });
        cookie::set(cookie::STRANGER, &format!("{}{}", self.name, begun.collect::<String>()), HOUR)
    }

    /// The same visitor, who has begun something. The answer must set this cookie.
    pub(crate) fn begin(&self, kind: Begun, secret: Secret<String>) -> SetCookie {
        let mut next = self.without(kind);
        next.begun.push((kind, secret));
        next.set_cookie()
    }

    /// The same visitor, for whom something of this kind is over. The answer must set this cookie.
    pub(crate) fn end(&self, kind: Begun) -> SetCookie {
        self.without(kind).set_cookie()
    }

    pub(crate) fn without(&self, kind: Begun) -> Self {
        let begun = self.begun.iter().filter(|(own, _)| *own != kind).cloned().collect();
        Self { name: self.name.clone(), begun }
    }
}

/// A secret for such a cookie or a link: 43 random characters.
pub(crate) fn new_secret() -> Secret<String> {
    Secret::new(random_base62(SECRET))
}

#[cfg(test)]
mod tests {
    use http::header;

    use super::*;

    fn back(set_cookie: &SetCookie) -> Stranger {
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, set_cookie.value().split(';').next().unwrap().parse().unwrap());
        Stranger::read(&headers)
    }

    #[test]
    fn a_browser_carries_what_it_has_begun() {
        let first = Stranger::read(&HeaderMap::new());
        let again = back(&first.set_cookie());
        assert_eq!((again.owner(), again.begun.len()), (first.owner(), 0));
        let secret = new_secret();
        let reset = back(&again.begin(Begun::Reset, secret.clone()));
        assert_eq!(reset.owner(), first.owner(), "forms in other tabs stay right");
        assert_eq!(reset.secret(Begun::Reset).unwrap().expose(), secret.expose());
        assert!(reset.secret(Begun::SignIn).is_none(), "one kind never passes for another");
        assert!(!format!("{reset:?}").contains(secret.expose()));
        assert!(back(&reset.set_cookie()).has_begun(Begun::Reset), "every page keeps it");
    }

    #[test]
    fn what_was_begun_in_one_tab_is_not_ended_by_another() {
        let first = Stranger::read(&HeaderMap::new());
        let mut all = first;
        for (kind, _) in Begun::ALL {
            all = back(&all.begin(kind, new_secret()));
        }
        assert!(Begun::ALL.iter().all(|(kind, _)| all.has_begun(*kind)));
        let (old, new) = (all.secret(Begun::Reset).unwrap().expose().clone(), new_secret());
        let all = back(&all.begin(Begun::Reset, new.clone()));
        assert_ne!(old, *new.expose());
        assert_eq!(all.secret(Begun::Reset).unwrap().expose(), new.expose(), "the newest link counts");
        let all = back(&all.end(Begun::Reset));
        assert!(!all.has_begun(Begun::Reset) && all.has_begun(Begun::SignUp));
    }

    #[test]
    fn a_strange_cookie_counts_as_none() {
        for odd in [
            "",
            "x",
            "..",
            &"a".repeat(23),
            &format!("{}.r", "a".repeat(22)),
            &format!("{}.r.short", "a".repeat(22)),
            &format!("{}.z.{}", "a".repeat(22), "b".repeat(43)),
            &format!("{}.r.{}.x", "a".repeat(22), "b".repeat(43)),
            &format!("{0}.r.{1}.r.{1}", "a".repeat(22), "b".repeat(43)),
        ] {
            assert!(Stranger::parse(odd).is_none(), "{odd}");
        }
    }
}
