use std::collections::BTreeMap;

use blance_common::{Secret, random_bytes};
use hmac::{Hmac, KeyInit as _, Mac as _};
use sha2::Sha256;
use subtle::ConstantTimeEq as _;

use crate::crypt::{Key, derive, open, seal};
use crate::{Master, Masters, VaultError};

/// What a data key is for. A key of one purpose cannot be used for another: the purpose is part of its wrapping.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Purpose {
    /// Seals API keys, passwords, addresses, notices.
    Customer,
    /// Seals the keys of model providers.
    Provider,
    /// Hashes tokens and keys that are looked up.
    Lookup,
    /// Chains the audit log.
    Audit,
    /// Hashes that must never change: barred people, the customer's name at a provider, e-mail addresses.
    Identity,
}

impl Purpose {
    pub const ALL: [Self; 5] = [Self::Customer, Self::Provider, Self::Lookup, Self::Audit, Self::Identity];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Customer => "customer",
            Self::Provider => "provider",
            Self::Lookup => "lookup",
            Self::Audit => "audit",
            Self::Identity => "identity",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.as_str() == text)
    }
}

/// What is hashed. Every domain has its own key, so a session token can never pass for an API key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Domain {
    ApiKey,
    Session,
    /// Tokens of devices and scripts.
    Token,
    /// Codes sent by mail or shown once.
    OneTimeCode,
    Csrf,
    KnownBrowser,
    /// What somebody typed to sign in: the name of its counter of wrong passwords.
    TypedName,
    TopupCode,
    /// `_once` fields and `Idempotency-Key`.
    FormToken,
    /// An e-mail address in lower case.
    Email,
    Barred,
    /// The customer's name at a model provider, and the key of their prompt cache there.
    EndUser,
}

impl Domain {
    const fn label(self) -> &'static str {
        match self {
            Self::ApiKey => "api-key",
            Self::Session => "session",
            Self::Token => "token",
            Self::OneTimeCode => "one-time-code",
            Self::Csrf => "csrf",
            Self::KnownBrowser => "known-browser",
            Self::TypedName => "typed-name",
            Self::TopupCode => "topup-code",
            Self::FormToken => "form-token",
            Self::Email => "email",
            Self::Barred => "barred",
            Self::EndUser => "end-user",
        }
    }

    const fn purpose(self) -> Purpose {
        match self {
            Self::Email | Self::Barred | Self::EndUser => Purpose::Identity,
            _ => Purpose::Lookup,
        }
    }
}

/// A row of the table `data_keys`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataKey {
    pub id: i64,
    pub purpose: Purpose,
    pub master_version: i64,
    pub wrapped: Vec<u8>,
    pub active: bool,
}

impl DataKey {
    /// A new random key, active, wrapped by the active master key.
    pub fn create(id: i64, purpose: Purpose, masters: &Masters) -> Self {
        let key: Key = Secret::new(random_bytes());
        Self::wrap(id, purpose, masters.active(), &key, true)
    }

    /// The keys an empty database starts with.
    pub fn first_set(masters: &Masters) -> Vec<Self> {
        (1..).zip(Purpose::ALL).map(|(id, purpose)| Self::create(id, purpose, masters)).collect()
    }

    /// The same key, wrapped by the active master key. Changing the master key touches only these rows.
    pub fn rewrap(&self, masters: &Masters) -> Result<Self, VaultError> {
        let key = self.unwrap_key(masters)?;
        Ok(Self::wrap(self.id, self.purpose, masters.active(), &key, self.active))
    }

    fn wrap(id: i64, purpose: Purpose, master: &Master, key: &Key, active: bool) -> Self {
        let wrapped = seal(&master.wrapping_key(), &place_of_key(id, purpose), key.expose());
        Self { id, purpose, master_version: master.version, wrapped, active }
    }

    fn unwrap_key(&self, masters: &Masters) -> Result<Key, VaultError> {
        let master = masters.version(self.master_version)?;
        let plain = open(&master.wrapping_key(), &place_of_key(self.id, self.purpose), &self.wrapped)
            .map_err(|_| VaultError::WrongMaster { version: self.master_version, given: master.fingerprint() })?;
        let key: [u8; 32] = plain.as_slice().try_into().map_err(|_| VaultError::Format)?;
        Ok(Secret::new(key))
    }
}

fn place_of_key(id: i64, purpose: Purpose) -> Vec<u8> {
    format!("data-key|{id}|{}", purpose.as_str()).into_bytes()
}

/// All data keys, opened. Built again when the table changes.
#[derive(Debug)]
pub struct Vault {
    rings: BTreeMap<Purpose, Ring>,
}

#[derive(Debug)]
struct Ring {
    active: i64,
    keys: BTreeMap<i64, Key>,
}

const FORMAT: u8 = 1;
const HEAD: usize = 9;

impl Vault {
    /// Fails when a purpose has no active key or a key does not open: the server must not start then.
    pub fn open(rows: &[DataKey], masters: &Masters) -> Result<Self, VaultError> {
        let mut rings = BTreeMap::new();
        for purpose in Purpose::ALL {
            let mut keys = BTreeMap::new();
            let mut active = None;
            for row in rows.iter().filter(|row| row.purpose == purpose) {
                keys.insert(row.id, row.unwrap_key(masters)?);
                if row.active {
                    active = Some(row.id);
                }
            }
            let active = active.ok_or(VaultError::NoActiveKey(purpose.as_str()))?;
            rings.insert(purpose, Ring { active, keys });
        }
        Ok(Self { rings })
    }

    /// Seals a value to its place, for example `api_keys.secret_enc|41|7`.
    ///
    /// The place names everything that gives the value its meaning. Copied to another row, column or owner it does not
    /// open. Format: `1 | data key id (8 bytes) | nonce | ciphertext | tag`.
    pub fn seal(&self, purpose: Purpose, place: &str, plain: &[u8]) -> Result<Vec<u8>, VaultError> {
        let ring = self.ring(purpose)?;
        let key = ring.keys.get(&ring.active).ok_or(VaultError::UnknownKey(ring.active))?;
        let mut out = Vec::with_capacity(HEAD + 24 + plain.len() + 16);
        out.push(FORMAT);
        out.extend_from_slice(&ring.active.to_be_bytes());
        let bound_to = [&out, place.as_bytes()].concat();
        out.extend(seal(key, &bound_to, plain));
        Ok(out)
    }

    /// [`VaultError::UnknownKey`] means that another server has made a new data key: load the table again, once.
    pub fn open_value(&self, purpose: Purpose, place: &str, blob: &[u8]) -> Result<Secret<Vec<u8>>, VaultError> {
        let id = key_id(blob)?;
        let key = self.ring(purpose)?.keys.get(&id).ok_or(VaultError::UnknownKey(id))?;
        let bound_to = [&blob[..HEAD], place.as_bytes()].concat();
        open(key, &bound_to, &blob[HEAD..]).map(|mut plain| Secret::new(std::mem::take(&mut *plain)))
    }

    /// [`Vault::open_value`] for text.
    pub fn open_text(&self, purpose: Purpose, place: &str, blob: &[u8]) -> Result<Secret<String>, VaultError> {
        let bytes = self.open_value(purpose, place, blob)?;
        std::str::from_utf8(bytes.expose()).map(|text| Secret::new(text.to_owned())).map_err(|_| VaultError::Format)
    }

    /// Whether a value was sealed with a key that is no longer the active one.
    pub fn needs_reseal(&self, purpose: Purpose, blob: &[u8]) -> bool {
        self.ring(purpose).is_ok_and(|ring| key_id(blob) != Ok(ring.active))
    }

    /// Keyed hash with the active key: what is stored.
    pub fn mac(&self, domain: Domain, data: &[u8]) -> [u8; 32] {
        self.macs(domain, data).next().unwrap_or_default()
    }

    /// Keyed hashes with the active key first, then with older ones: what is looked up. During a rotation a stored
    /// hash can be of either kind.
    pub fn macs<'v>(&'v self, domain: Domain, data: &'v [u8]) -> impl Iterator<Item = [u8; 32]> + 'v {
        let ring = self.rings.get(&domain.purpose());
        let active = ring.map(|r| r.active);
        let newest_first = ring.into_iter().flat_map(|r| r.keys.iter().rev());
        let (mut first, mut rest) = (Vec::new(), Vec::new());
        for (id, key) in newest_first {
            if Some(*id) == active { first.push(key) } else { rest.push(key) }
        }
        first.into_iter().chain(rest).map(move |key| hmac(&derive(key, b"core/v1/lookup", domain.label()), data))
    }

    /// One link of the audit chain: covers the link before it.
    pub fn chain(&self, previous: &[u8], entry: &[u8]) -> Result<[u8; 32], VaultError> {
        let ring = self.ring(Purpose::Audit)?;
        let key = ring.keys.get(&ring.active).ok_or(VaultError::UnknownKey(ring.active))?;
        Ok(link(key, previous, entry))
    }

    /// Whether a stored link is right. Links from before a renewal of the audit key were made with an older key.
    pub fn is_chained(&self, previous: &[u8], entry: &[u8], stored: &[u8]) -> bool {
        self.ring(Purpose::Audit)
            .is_ok_and(|ring| ring.keys.values().any(|key| same(&link(key, previous, entry), stored)))
    }

    fn ring(&self, purpose: Purpose) -> Result<&Ring, VaultError> {
        self.rings.get(&purpose).ok_or(VaultError::NoActiveKey(purpose.as_str()))
    }
}

fn link(key: &Key, previous: &[u8], entry: &[u8]) -> [u8; 32] {
    let length = u64::try_from(previous.len()).unwrap_or(u64::MAX).to_be_bytes();
    hmac(&derive(key, b"core/v1/audit", "chain"), &[&length, previous, entry].concat())
}

/// Compares two secrets without telling by the time taken where they differ.
pub fn same(a: &[u8], b: &[u8]) -> bool {
    a.ct_eq(b).into()
}

fn key_id(blob: &[u8]) -> Result<i64, VaultError> {
    let (format, rest) = blob.split_first().ok_or(VaultError::Format)?;
    let id = rest.first_chunk::<8>().ok_or(VaultError::Format)?;
    if *format == FORMAT { Ok(i64::from_be_bytes(*id)) } else { Err(VaultError::Format) }
}

#[expect(clippy::expect_used, reason = "HMAC takes a key of any length")]
fn hmac(key: &Key, data: &[u8]) -> [u8; 32] {
    let mut mac = Hmac::<Sha256>::new_from_slice(key.expose()).expect("any length is accepted");
    mac.update(data);
    mac.finalize().into_bytes().into()
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use proptest::prelude::*;

    use super::*;

    fn masters() -> Masters {
        Masters::new(Master::new(1, [1; 32]), Vec::new())
    }

    fn vault() -> Vault {
        Vault::open(&DataKey::first_set(&masters()), &masters()).unwrap()
    }

    #[test]
    fn a_value_opens_only_in_its_own_place_and_unchanged() {
        let vault = vault();
        let place = "api_keys.secret_enc|41|7";
        let blob = vault.seal(Purpose::Customer, place, b"sk-blc-secret").unwrap();
        assert_eq!(vault.open_value(Purpose::Customer, place, &blob).unwrap().expose(), b"sk-blc-secret");
        assert_eq!(vault.open_text(Purpose::Customer, place, &blob).unwrap().expose(), "sk-blc-secret");
        for other in ["api_keys.secret_enc|42|7", "api_keys.secret_enc|41|8", "users.password_enc|41", ""] {
            assert_eq!(vault.open_value(Purpose::Customer, other, &blob).unwrap_err(), VaultError::Closed, "{other}");
        }
        assert!(vault.open_value(Purpose::Provider, place, &blob).is_err());
        for at in 0..blob.len() {
            let mut changed = blob.clone();
            changed[at] ^= 1;
            assert!(vault.open_value(Purpose::Customer, place, &changed).is_err(), "byte {at}");
            assert!(vault.open_value(Purpose::Customer, place, &blob[..at]).is_err(), "cut at {at}");
        }
    }

    #[test]
    fn the_same_text_is_never_sealed_twice_the_same_way() {
        let vault = vault();
        let all: HashSet<Vec<u8>> = (0..100).map(|_| vault.seal(Purpose::Customer, "p", b"x").unwrap()).collect();
        assert_eq!(all.len(), 100);
    }

    #[test]
    fn a_new_master_key_changes_only_the_wrapping() {
        let old = masters();
        let rows = DataKey::first_set(&old);
        let before = Vault::open(&rows, &old).unwrap();
        let blob = before.seal(Purpose::Customer, "p", b"x").unwrap();
        let both = Masters::new(Master::new(2, [2; 32]), vec![Master::new(1, [1; 32])]);
        let rewrapped: Vec<DataKey> = rows.iter().map(|row| row.rewrap(&both).unwrap()).collect();
        assert!(rewrapped.iter().all(|row| row.master_version == 2));
        let only_new = Masters::new(Master::new(2, [2; 32]), Vec::new());
        let after = Vault::open(&rewrapped, &only_new).unwrap();
        assert_eq!(after.open_value(Purpose::Customer, "p", &blob).unwrap().expose(), b"x");
        assert_eq!(after.mac(Domain::ApiKey, b"k"), before.mac(Domain::ApiKey, b"k"));
        assert!(matches!(Vault::open(&rows, &only_new).unwrap_err(), VaultError::WrongMaster { version: 1, .. }));
    }

    #[test]
    fn a_wrong_master_key_is_noticed_at_once() {
        let rows = DataKey::first_set(&masters());
        let wrong = Masters::new(Master::new(1, [9; 32]), Vec::new());
        let error = Vault::open(&rows, &wrong).unwrap_err();
        assert!(error.to_string().contains(&wrong.active().fingerprint()), "{error}");
    }

    #[test]
    fn after_a_rotation_old_values_open_and_old_hashes_are_still_found() {
        let masters = masters();
        let mut rows = DataKey::first_set(&masters);
        let before = Vault::open(&rows, &masters).unwrap();
        let blob = before.seal(Purpose::Customer, "p", b"x").unwrap();
        let stored = before.mac(Domain::ApiKey, b"k");
        for row in rows.iter_mut().filter(|r| matches!(r.purpose, Purpose::Customer | Purpose::Lookup)) {
            row.active = false;
        }
        rows.push(DataKey::create(10, Purpose::Customer, &masters));
        rows.push(DataKey::create(11, Purpose::Lookup, &masters));
        let after = Vault::open(&rows, &masters).unwrap();
        assert_eq!(after.open_value(Purpose::Customer, "p", &blob).unwrap().expose(), b"x");
        assert!(after.needs_reseal(Purpose::Customer, &blob));
        let again = after.seal(Purpose::Customer, "p", b"x").unwrap();
        assert!(!after.needs_reseal(Purpose::Customer, &again));
        // The server that has not loaded the new key yet says so, and does not say "changed".
        assert_eq!(before.open_value(Purpose::Customer, "p", &again).unwrap_err(), VaultError::UnknownKey(10));
        assert_ne!(after.mac(Domain::ApiKey, b"k"), stored);
        assert_eq!(after.macs(Domain::ApiKey, b"k").count(), 2);
        assert!(after.macs(Domain::ApiKey, b"k").any(|mac| mac == stored));
        // Identity does not move with the lookup key.
        assert_eq!(after.mac(Domain::Email, b"a@example.com"), before.mac(Domain::Email, b"a@example.com"));
    }

    #[test]
    fn a_wrapped_key_cannot_change_its_purpose() {
        let mut rows = DataKey::first_set(&masters());
        rows[0].purpose = Purpose::Provider;
        rows[1].purpose = Purpose::Customer;
        assert!(Vault::open(&rows, &masters()).is_err());
        rows.retain(|row| row.purpose != Purpose::Audit);
        assert!(Vault::open(&rows[2..], &masters()).is_err());
    }

    #[test]
    fn every_domain_has_its_own_hash() {
        let vault = vault();
        let domains = [
            Domain::ApiKey,
            Domain::Session,
            Domain::Token,
            Domain::OneTimeCode,
            Domain::Csrf,
            Domain::KnownBrowser,
            Domain::TypedName,
            Domain::TopupCode,
            Domain::FormToken,
            Domain::Email,
            Domain::Barred,
            Domain::EndUser,
        ];
        let all: HashSet<[u8; 32]> = domains.iter().map(|d| vault.mac(*d, b"same")).collect();
        assert_eq!(all.len(), domains.len());
    }

    #[test]
    fn the_audit_chain_notices_every_change() {
        let vault = vault();
        let first = vault.chain(b"", b"one").unwrap();
        let second = vault.chain(&first, b"two").unwrap();
        assert_ne!(vault.chain(&first, b"twO").unwrap(), second);
        assert_ne!(vault.chain(b"", b"two").unwrap(), second);
        assert!(vault.is_chained(&first, b"two", &second));
        assert!(!vault.is_chained(&first, b"twO", &second) && !vault.is_chained(b"", b"two", &second));
        // Where one part ends and the next begins is part of the hash.
        assert_ne!(vault.chain(b"ab", b"c").unwrap(), vault.chain(b"a", b"bc").unwrap());
    }

    #[test]
    fn purposes_have_names_for_the_table() {
        for purpose in Purpose::ALL {
            assert_eq!(Purpose::parse(purpose.as_str()), Some(purpose));
        }
        assert_eq!(Purpose::parse("other"), None);
        assert!(same(b"ab", b"ab") && !same(b"ab", b"ac") && !same(b"ab", b"abc"));
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(128))]
        #[test]
        fn whatever_is_sealed_opens_again(plain in proptest::collection::vec(any::<u8>(), 0..300), place in "[a-z._|0-9]{1,40}") {
            let vault = vault();
            let blob = vault.seal(Purpose::Provider, &place, &plain).unwrap();
            let opened = vault.open_value(Purpose::Provider, &place, &blob).unwrap();
            prop_assert_eq!(opened.expose(), &plain);
        }

        #[test]
        fn opening_random_bytes_never_panics(blob in proptest::collection::vec(any::<u8>(), 0..120)) {
            prop_assert!(vault().open_value(Purpose::Customer, "p", &blob).is_err());
        }
    }
}
