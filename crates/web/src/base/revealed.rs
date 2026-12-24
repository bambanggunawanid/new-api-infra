//! Keys that a customer has made visible: for ten minutes the browser that asked shows them again without asking, so that a
//! reload or another language of the example does not cost another confirmation. In memory only, like the answers in
//! [`again`](super::again).

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use blance_common::{Id, Key, Ms, Secret};

/// As long as a new key is shown (50-web.md 0.4).
const SHOWN: Duration = Duration::from_secs(10 * 60);
const MOST: usize = 10_000;

/// By session and key.
type Known = HashMap<(String, Id<Key>), (Ms, Secret<String>)>;

#[derive(Default)]
pub(crate) struct Revealed(Mutex<Known>);

impl Revealed {
    /// This session has just seen this key.
    pub fn keep(&self, session: &str, key: Id<Key>, secret: Secret<String>, now: Ms) {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.retain(|_, (at, _)| now.since(*at) < SHOWN);
        if all.len() < MOST {
            all.insert((session.to_owned(), key), (now, secret));
        }
    }

    /// The key, while this session may see it.
    pub fn get(&self, session: &str, key: Id<Key>, now: Ms) -> Option<Secret<String>> {
        let all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (at, secret) = all.get(&(session.to_owned(), key))?;
        (now.since(*at) < SHOWN).then(|| secret.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_shown_for_ten_minutes_and_only_to_the_session_that_asked() {
        let (revealed, now, key) = (Revealed::default(), Ms::new(1_000_000), Id::<Key>::random());
        revealed.keep("a", key, Secret::new("sk-1".to_owned()), now);
        assert_eq!(revealed.get("a", key, now).unwrap().expose(), "sk-1");
        assert!(revealed.get("b", key, now).is_none() && revealed.get("a", Id::random(), now).is_none());
        assert!(revealed.get("a", key, now.plus(SHOWN)).is_none());
    }
}
