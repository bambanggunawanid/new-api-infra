use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::str::FromStr;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{Ms, wib};

const BASE62: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
/// Letters that are hard to confuse on paper: no 0, O, 1, I.
const BASE32: &[u8; 32] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
const LEN: usize = 16;

/// Random bytes from the operating system.
///
/// # Panics
/// When the system cannot give random bytes. No secret may be made then, so ending the operation is the safe answer.
#[expect(clippy::expect_used, reason = "a key made without randomness would be worse than none")]
pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).expect("the operating system gives random bytes");
    bytes
}

/// `count` random characters of 0-9, A-Z, a-z; every character equally likely.
pub fn random_base62(count: usize) -> String {
    let mut text = String::with_capacity(count);
    while text.len() < count {
        // 248 = 4 × 62: the few larger values are thrown away, otherwise the first characters would be more frequent.
        for byte in random_bytes::<48>().into_iter().filter(|b| *b < 248).take(count - text.len()) {
            text.push(char::from(BASE62[usize::from(byte % 62)]));
        }
    }
    text
}

/// What kind of thing a public id names.
pub trait Prefix: 'static {
    const PREFIX: &'static str;
}

macro_rules! kinds {
    ($($(#[$doc:meta])* $name:ident = $prefix:literal;)*) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, Debug)]
        pub enum $name {}
        impl Prefix for $name {
            const PREFIX: &'static str = $prefix;
        }
    )*};
}

kinds! {
    /// A customer.
    Usr = "usr_";
    /// An API key.
    Key = "key_";
    /// A model request.
    Req = "req_";
    /// A signed-in command line or desktop app.
    Dev = "dev_";
    /// A personal token.
    Tok = "tok_";
    /// A Telegram link.
    Tgl = "tgl_";
    /// A notice on its way out.
    Out = "out_";
}

/// A public id such as `key_7Kq2mZ0aBcDeFgHi`. It appears in addresses and answers; row numbers never do.
pub struct Id<K> {
    chars: [u8; LEN],
    kind: PhantomData<fn() -> K>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("this is not a valid id")]
pub struct IdError;

impl<K: Prefix> Id<K> {
    pub fn random() -> Self {
        let mut chars = [0u8; LEN];
        chars.copy_from_slice(random_base62(LEN).as_bytes());
        Self { chars, kind: PhantomData }
    }
}

impl<K> Clone for Id<K> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<K> Copy for Id<K> {}
impl<K> PartialEq for Id<K> {
    fn eq(&self, other: &Self) -> bool {
        self.chars == other.chars
    }
}
impl<K> Eq for Id<K> {}
impl<K> PartialOrd for Id<K> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl<K> Ord for Id<K> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.chars.cmp(&other.chars)
    }
}
impl<K> Hash for Id<K> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.chars.hash(state);
    }
}

impl<K: Prefix> fmt::Display for Id<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(K::PREFIX)?;
        self.chars.iter().try_for_each(|c| fmt::Write::write_char(f, char::from(*c)))
    }
}

impl<K: Prefix> fmt::Debug for Id<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl<K: Prefix> FromStr for Id<K> {
    type Err = IdError;
    fn from_str(text: &str) -> Result<Self, IdError> {
        let rest = text.strip_prefix(K::PREFIX).ok_or(IdError)?;
        let chars: [u8; LEN] = rest.as_bytes().try_into().map_err(|_| IdError)?;
        if chars.iter().all(u8::is_ascii_alphanumeric) { Ok(Self { chars, kind: PhantomData }) } else { Err(IdError) }
    }
}

impl<K: Prefix> Serialize for Id<K> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de, K: Prefix> Deserialize<'de> for Id<K> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?.parse().map_err(D::Error::custom)
    }
}

macro_rules! row_ids {
    ($($(#[$doc:meta])* $name:ident;)*) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(pub i64);
    )*};
}

row_ids! {
    /// Row number in `users`. Stays inside the server.
    UserId;
    /// Row number in `api_keys`.
    KeyId;
    /// Row number in `models`.
    ModelId;
    /// Row number in `providers`.
    ProviderId;
    /// Row number in `prices`.
    PriceId;
    /// Row number in `requests`.
    RequestId;
    /// Row number in `operators`.
    OperatorId;
}

/// The number of a payment, `TU-20261223-7KQ2MZ`: the date in Jakarta and six random characters (PAR-195).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OrderId([u8; 18]);

impl OrderId {
    pub fn new(now: Ms) -> Self {
        let (year, month, day) = wib::date(now);
        let mut text = format!("TU-{year:04}{month:02}{day:02}-");
        for byte in random_bytes::<6>() {
            text.push(char::from(BASE32[usize::from(byte % 32)]));
        }
        text.parse().unwrap_or(Self(*b"TU-00000000-222222"))
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or_default()
    }
}

impl FromStr for OrderId {
    type Err = IdError;
    fn from_str(text: &str) -> Result<Self, IdError> {
        let bytes: [u8; 18] = text.as_bytes().try_into().map_err(|_| IdError)?;
        let shape = bytes.starts_with(b"TU-")
            && bytes[3..11].iter().all(u8::is_ascii_digit)
            && bytes[11] == b'-'
            && bytes[12..].iter().all(|b| BASE32.contains(b));
        if shape { Ok(Self(bytes)) } else { Err(IdError) }
    }
}

impl fmt::Display for OrderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl fmt::Debug for OrderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for OrderId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for OrderId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?.parse().map_err(D::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn an_id_reads_back_and_belongs_to_one_kind() {
        let id = Id::<Key>::random();
        let text = id.to_string();
        assert!(text.starts_with("key_") && text.len() == 20, "{text}");
        assert_eq!(text.parse::<Id<Key>>(), Ok(id));
        assert_eq!(text.parse::<Id<Usr>>(), Err(IdError));
        assert_eq!(serde_json::to_string(&id).unwrap(), format!("\"{text}\""));
        assert_eq!(serde_json::from_str::<Id<Key>>(&format!("\"{text}\"")).unwrap(), id);
    }

    #[test]
    fn nothing_but_letters_and_digits_of_the_right_length_is_an_id() {
        for wrong in [
            "",
            "key_",
            "key_short",
            "key_7Kq2mZ0aBcDeFgH/",
            "key_7Kq2mZ0aBcDeFgHiX",
            "KEY_7Kq2mZ0aBcDeFgHi",
            "key_7Kq2mZ0aBcDeFgé",
        ] {
            assert_eq!(wrong.parse::<Id<Key>>(), Err(IdError), "{wrong}");
        }
    }

    #[test]
    fn random_text_uses_every_character_and_does_not_repeat() {
        let long = random_base62(20_000);
        assert_eq!(long.len(), 20_000);
        let used: HashSet<char> = long.chars().collect();
        assert_eq!(used.len(), 62);
        // Each character is expected about 323 times; a biased draw would show clearly.
        for c in used {
            let times = long.matches(c).count();
            assert!((200..450).contains(&times), "{c}: {times}");
        }
        let ids: HashSet<Id<Usr>> = (0..10_000).map(|_| Id::random()).collect();
        assert_eq!(ids.len(), 10_000);
    }

    #[test]
    fn par_195_order_numbers_carry_the_date_in_jakarta() {
        let late = Ms::parse("2026-12-23T17:30:00Z").unwrap();
        let id = OrderId::new(late);
        assert!(id.as_str().starts_with("TU-20261224-"), "{id}");
        assert_eq!(id.to_string().parse::<OrderId>(), Ok(id));
        for wrong in [
            "TU-20261224-ABCDE",
            "TU-20261224-ABCDE0",
            "TU-2026122A-ABCDEF",
            "XX-20261224-ABCDEF",
            "TU-20261224_ABCDEF",
        ] {
            assert_eq!(wrong.parse::<OrderId>(), Err(IdError), "{wrong}");
        }
    }
}
