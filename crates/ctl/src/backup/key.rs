//! The pair of keys for copies. The public one is in `.env`; the private one is on paper and never stays here.
//!
//! Two kinds are read: the classic one, which every `age` program opens, also the one of Ubuntu 24.04, and the newer one
//! that a future quantum computer cannot break, which needs `age` 1.3 or later.
#![expect(deprecated, reason = "classic keys stay readable by the age program that Ubuntu ships")]

use std::str::FromStr as _;

use age::secrecy::ExposeSecret as _;
use blance_common::Secret;

use crate::trouble::{Result, Trouble};

/// What copies are encrypted to.
pub struct Public(Box<dyn age::Recipient>);

impl Public {
    pub fn parse(text: &str) -> Option<Self> {
        if let Ok(key) = age::x25519::Recipient::from_str(text) {
            return Some(Self(Box::new(key)));
        }
        age::pq::Recipient::from_str(text).ok().map(|key| Self(Box::new(key)))
    }

    pub fn recipient(&self) -> &dyn age::Recipient {
        &*self.0
    }
}

/// What opens them.
pub struct Private {
    identity: Box<dyn age::Identity>,
    /// The public key that belongs to it.
    pub public: String,
}

impl Private {
    /// Reads the key as `age-keygen` writes it: comments, then one line. Capital letters do not matter.
    pub fn parse(text: &Secret<String>) -> Result<Self> {
        let line = text.expose().lines().map(str::trim).find(|line| !line.is_empty() && !line.starts_with('#'));
        let line = Secret::new(line.unwrap_or_default().to_ascii_uppercase());
        if let Ok(key) = age::x25519::Identity::from_str(line.expose()) {
            return Ok(Self { public: key.to_public().to_string(), identity: Box::new(key) });
        }
        if let Ok(key) = age::pq::Identity::from_str(line.expose()) {
            return Ok(Self { public: key.to_public().to_string(), identity: Box::new(key) });
        }
        Err(Trouble::new("This is not a private backup key.")
            .next("It begins with AGE-SECRET-KEY-1 and has 74 characters"))
    }

    pub fn identity(&self) -> &dyn age::Identity {
        &*self.identity
    }
}

/// A new pair: the private key and the public one.
pub fn new_pair() -> (Secret<String>, String) {
    let key = age::x25519::Identity::generate();
    (Secret::new(key.to_string().expose_secret().to_owned()), key.to_public().to_string())
}

/// Whether a text is a private key by mistake.
pub fn is_private(text: &str) -> bool {
    text.trim().get(..14).is_some_and(|head| head.eq_ignore_ascii_case("AGE-SECRET-KEY"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_kinds_are_read() {
        let (private, public) = new_pair();
        assert_eq!(Private::parse(&private).unwrap().public, public);
        assert!(Public::parse(&public).is_some());
        assert!(is_private(private.expose()) && !is_private(&public));

        let new = age::pq::Identity::generate();
        let private = Secret::new(format!("# created: today\n{}\n", new.to_string().expose_secret()).to_lowercase());
        let public = Private::parse(&private).unwrap().public;
        assert!(public.starts_with("age1pq1") && Public::parse(&public).is_some());
        assert!(Public::parse("age1nonsense").is_none());
        assert!(Private::parse(&Secret::new("hunter2".to_owned())).is_err());
    }
}
