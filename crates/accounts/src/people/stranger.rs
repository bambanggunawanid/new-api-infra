//! A visitor who is not signed in. The cookie `__Host-pre` holds a random name, which protects the forms before sign-in,
//! and the secret of whatever this browser has begun: a sign-up, a sign-in that waits for its code, or an opened link.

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
    begun: Option<(Begun, Secret<String>)>,
    /// The browser does not have this cookie yet.
    is_new: bool,
}

impl Stranger {
    /// Reads the cookie, or makes a new name.
    pub fn read(headers: &HeaderMap) -> Self {
        cookie::read(headers, cookie::STRANGER).and_then(Self::parse).unwrap_or_else(|| Self {
            name: random_base62(NAME),
            begun: None,
            is_new: true,
        })
    }

    fn parse(value: &str) -> Option<Self> {
        let is_random =
            |text: &str, length: usize| text.len() == length && text.bytes().all(|b| b.is_ascii_alphanumeric());
        let mut parts = value.split('.');
        let name = parts.next().filter(|name| is_random(name, NAME))?.to_owned();
        let begun = match (parts.next(), parts.next(), parts.next()) {
            (None, ..) => None,
            (Some(kind), Some(secret), None) if is_random(secret, SECRET) => {
                let (begun, _) = Begun::ALL.into_iter().find(|(_, letter)| *letter == kind)?;
                Some((begun, Secret::new(secret.to_owned())))
            }
            _ => return None,
        };
        Some(Self { name, begun, is_new: false })
    }

    /// Whose the form token is. Never the name of a session.
    pub(crate) fn owner(&self) -> String {
        format!("stranger|{}", self.name)
    }

    /// The secret of something that was begun, if it is of this kind.
    pub(crate) fn secret(&self, kind: Begun) -> Option<&Secret<String>> {
        self.begun.as_ref().filter(|(own, _)| *own == kind).map(|(_, secret)| secret)
    }

    /// What this browser has begun.
    pub fn begun(&self) -> Option<Begun> {
        self.begun.as_ref().map(|(kind, _)| *kind)
    }

    /// The cookie for a page with a form. `None`: the browser has it.
    pub fn set_cookie(&self) -> Option<SetCookie> {
        self.is_new.then(|| self.cookie())
    }

    /// The same visitor, who has begun something. The answer must set this cookie.
    pub(crate) fn begin(&self, kind: Begun, secret: Secret<String>) -> SetCookie {
        Self { begun: Some((kind, secret)), ..self.clone() }.cookie()
    }

    fn cookie(&self) -> SetCookie {
        let begun = self.begun.as_ref().and_then(|(kind, secret)| {
            let (_, letter) = Begun::ALL.into_iter().find(|(own, _)| own == kind)?;
            Some(format!(".{letter}.{}", secret.expose()))
        });
        cookie::set(cookie::STRANGER, &format!("{}{}", self.name, begun.unwrap_or_default()), HOUR)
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
        let again = back(&first.set_cookie().unwrap());
        assert_eq!((again.owner(), again.begun()), (first.owner(), None));
        assert!(again.set_cookie().is_none());
        let secret = new_secret();
        let reset = back(&again.begin(Begun::Reset, secret.clone()));
        assert_eq!(reset.owner(), first.owner(), "forms in other tabs stay right");
        assert_eq!(reset.secret(Begun::Reset).unwrap().expose(), secret.expose());
        assert!(reset.secret(Begun::SignIn).is_none(), "one kind never passes for another");
        assert!(!format!("{reset:?}").contains(secret.expose()));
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
        ] {
            assert!(Stranger::parse(odd).is_none(), "{odd}");
        }
    }
}
