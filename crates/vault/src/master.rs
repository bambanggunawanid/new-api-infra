use blance_common::{FromEnv, Secret, random_bytes};
use data_encoding::{BASE64, HEXLOWER};
use sha2::{Digest as _, Sha256};

use crate::VaultError;
use crate::crypt::{Key, derive};

/// The key that opens all others. It lives in the server's settings and on paper.
#[derive(Clone, Debug)]
pub struct Master {
    pub version: i64,
    key: Key,
}

impl Master {
    pub const fn new(version: i64, key: [u8; 32]) -> Self {
        Self { version, key: Secret::new(key) }
    }

    pub fn random(version: i64) -> Self {
        Self::new(version, random_bytes())
    }

    /// First 8 hexadecimal characters of its SHA-256: shown to compare with the paper copy.
    pub fn fingerprint(&self) -> String {
        HEXLOWER.encode(&Sha256::digest(self.key.expose())[..4])
    }

    /// `2:<base64>`, as it stands in `CORE_MASTER_KEYS`.
    pub fn to_setting(&self) -> Secret<String> {
        Secret::new(format!("{}:{}", self.version, BASE64.encode(self.key.expose())))
    }

    pub(crate) fn wrapping_key(&self) -> Key {
        derive(&self.key, b"core/v1", "wrap-data-key")
    }
}

/// `CORE_MASTER_KEYS`: the active key first, then older ones that are still needed.
#[derive(Clone, Debug)]
pub struct Masters {
    active: Master,
    older: Vec<Master>,
}

impl Masters {
    pub const fn new(active: Master, older: Vec<Master>) -> Self {
        Self { active, older }
    }

    pub const fn active(&self) -> &Master {
        &self.active
    }

    pub(crate) fn version(&self, version: i64) -> Result<&Master, VaultError> {
        std::iter::once(&self.active)
            .chain(&self.older)
            .find(|m| m.version == version)
            .ok_or_else(|| VaultError::WrongMaster { version, given: self.active.fingerprint() })
    }
}

impl FromEnv for Masters {
    fn from_env(text: &str) -> Result<Self, String> {
        const SHAPE: &str = "write version:key, for example 1:<32 bytes in base64>, the active key first";
        let mut all = Vec::new();
        for part in text.split(',').map(str::trim) {
            let (version, key) = part.split_once(':').ok_or(SHAPE)?;
            let version: i64 = version.trim().parse().map_err(|_| SHAPE)?;
            let bytes = BASE64.decode(key.trim().as_bytes()).map_err(|_| "a key is not valid base64")?;
            let key: [u8; 32] = bytes.try_into().map_err(|_| "a key does not have 32 bytes")?;
            if version < 1 || all.iter().any(|m: &Master| m.version == version) {
                return Err("every key needs its own version from 1 up".to_owned());
            }
            all.push(Master::new(version, key));
        }
        let mut all = all.into_iter();
        let active = all.next().ok_or(SHAPE)?;
        Ok(Self { active, older: all.collect() })
    }
}

#[cfg(test)]
mod tests {
    use blance_common::Env;

    use super::*;

    #[test]
    fn the_setting_reads_back_and_shows_only_a_fingerprint() {
        let (new, old) = (Master::new(2, [2; 32]), Master::new(1, [1; 32]));
        let text = format!("{},{}", new.to_setting().expose(), old.to_setting().expose());
        let env = Env::from_pairs([("CORE_MASTER_KEYS", text)]);
        let mut read = env.reader();
        let masters = read.need::<Masters>("CORE_MASTER_KEYS").unwrap();
        assert_eq!((masters.active().version, masters.active().fingerprint()), (2, new.fingerprint()));
        assert_eq!(new.fingerprint().len(), 8);
        assert_eq!(masters.version(1).unwrap().fingerprint(), old.fingerprint());
        assert!(matches!(masters.version(3), Err(VaultError::WrongMaster { version: 3, .. })));
        assert_eq!(format!("{new:?}"), "Master { version: 2, key: [secret] }");
    }

    #[test]
    fn a_wrong_setting_is_explained_without_repeating_it() {
        for (text, says) in [
            ("abc", "write version:key"),
            ("1:not base64!", "not valid base64"),
            ("1:AAAA", "does not have 32 bytes"),
            ("0:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=", "from 1 up"),
        ] {
            let error = Masters::from_env(text).unwrap_err();
            assert!(error.contains(says) && !error.contains("not base64!"), "{error}");
        }
        let twice = format!("{0},{0}", Master::new(1, [1; 32]).to_setting().expose());
        assert!(Masters::from_env(&twice).is_err());
    }
}
