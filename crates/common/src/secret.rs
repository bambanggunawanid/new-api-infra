use std::fmt;

use serde::{Deserialize, Deserializer};
use zeroize::Zeroize;

/// A value that must not appear in a log, an error or an answer by accident.
///
/// It has no `Display` and cannot be serialised, its `Debug` prints `[secret]`, and its memory is wiped when it is
/// dropped. [`Secret::expose`] is the only way in, so every use can be found by searching for that word.
#[derive(Clone, Default)]
pub struct Secret<T: Zeroize>(T);

impl<T: Zeroize> Secret<T> {
    pub const fn new(value: T) -> Self {
        Self(value)
    }

    pub const fn expose(&self) -> &T {
        &self.0
    }
}

impl<T: Zeroize> Drop for Secret<T> {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl<T: Zeroize> fmt::Debug for Secret<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[secret]")
    }
}

impl<T: Zeroize> From<T> for Secret<T> {
    fn from(value: T) -> Self {
        Self(value)
    }
}

impl<'de, T: Zeroize + Deserialize<'de>> Deserialize<'de> for Secret<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        T::deserialize(deserializer).map(Self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug)]
    #[expect(dead_code, reason = "only its Debug output matters")]
    struct Settings {
        user: &'static str,
        password: Secret<String>,
    }

    #[test]
    fn a_secret_inside_a_structure_is_not_printed() {
        let settings = Settings { user: "mail", password: Secret::new("hunter2".to_owned()) };
        assert_eq!(format!("{settings:?}"), "Settings { user: \"mail\", password: [secret] }");
        assert_eq!(settings.password.expose(), "hunter2");
    }

    #[test]
    fn a_secret_can_be_read_from_json() {
        let secret: Secret<String> = serde_json::from_str("\"abc\"").unwrap();
        assert_eq!(secret.expose(), "abc");
    }
}
