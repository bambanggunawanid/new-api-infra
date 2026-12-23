use blance_common::{Secret, random_bytes};
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305};
use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::VaultError;

pub(crate) type Key = Secret<[u8; 32]>;

/// `nonce (24) | ciphertext | tag (16)`. A random nonce of 24 bytes needs no counter.
#[expect(clippy::expect_used, reason = "fails only above 256 GB of text")]
pub(crate) fn seal(key: &Key, bound_to: &[u8], plain: &[u8]) -> Vec<u8> {
    let nonce = random_bytes::<24>();
    let sealed = cipher(key)
        .encrypt((&nonce).into(), Payload { msg: plain, aad: bound_to })
        .expect("the text is far below the cipher's limit");
    [nonce.as_slice(), &sealed].concat()
}

pub(crate) fn open(key: &Key, bound_to: &[u8], blob: &[u8]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    let (nonce, sealed) = blob.split_first_chunk::<24>().ok_or(VaultError::Format)?;
    cipher(key)
        .decrypt(nonce.into(), Payload { msg: sealed, aad: bound_to })
        .map(Zeroizing::new)
        .map_err(|_| VaultError::Closed)
}

/// One key for one use, made from a parent key.
#[expect(clippy::expect_used, reason = "32 bytes is always a valid output length")]
pub(crate) fn derive(parent: &Key, salt: &[u8], label: &str) -> Key {
    let mut out = [0u8; 32];
    Hkdf::<Sha256>::new(Some(salt), parent.expose()).expand(label.as_bytes(), &mut out).expect("32 bytes fit");
    Secret::new(out)
}

fn cipher(key: &Key) -> XChaCha20Poly1305 {
    XChaCha20Poly1305::new(key.expose().into())
}
