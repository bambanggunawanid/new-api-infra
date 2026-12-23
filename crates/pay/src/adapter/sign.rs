//! The providers' signatures. All of them are lower-case hex.

use data_encoding::HEXLOWER;
use hmac::{Hmac, KeyInit as _, Mac as _};
use sha2::{Digest as _, Sha256, Sha512};

/// HMAC-SHA256 over the parts, one after the other.
pub(crate) fn hmac_sha256(key: &str, parts: &[&[u8]]) -> String {
    // A key of any length works, so the empty text, which matches no signature, is never seen.
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(key.as_bytes()) else { return String::new() };
    parts.iter().for_each(|part| mac.update(part));
    HEXLOWER.encode(&mac.finalize().into_bytes())
}

pub(crate) fn hmac_sha512(key: &str, message: &[u8]) -> String {
    let Ok(mut mac) = Hmac::<Sha512>::new_from_slice(key.as_bytes()) else { return String::new() };
    mac.update(message);
    HEXLOWER.encode(&mac.finalize().into_bytes())
}

pub(crate) fn sha256(message: &[u8]) -> String {
    HEXLOWER.encode(&Sha256::digest(message))
}

/// Compares in the same time, wherever the first difference is. Capital letters are accepted, an empty text never.
pub(crate) fn is_same(expected: &str, given: &str) -> bool {
    let given = given.trim().to_ascii_lowercase();
    !expected.is_empty() && blance_vault::same(expected.as_bytes(), given.as_bytes())
}

/// Checks the published examples: `blance-server selftest`. Returns how many there are, or the first that is wrong.
pub fn selftest() -> Result<usize, &'static str> {
    let duitku = "DXXXXCX80TZJ85Q70QCI";
    let tripay = "EXAMPLEonlyPrivateKey0123456789";
    let examples = [
        (
            "Tripay, a new payment",
            hmac_sha256("ytf6ooi2gmlNPfpchd94jDOk8hRWOu", &[b"T0001", b"INV55567", b"1500000"]),
            "9f167eba844d1fcb369404e2bda53702e2f78f7aa12e91da6715414e65b8c86a",
        ),
        (
            "Tripay, a new payment of ours",
            hmac_sha256(tripay, &[b"T12345", b"TU-20261220-7K3QF9", b"100000"]),
            "3dfd0e6d07e422b8b3338e126d5c45ac02b8d958e1fe5658877f7a2a60a879cb",
        ),
        (
            "Duitku, the status of a payment",
            hmac_sha256(duitku, &[b"DXXXX", b"ORDER123"]),
            "b80fd7de2ea8d95da86994ea0ba547bcdcd4451935929ee85ce52f04f3d98fd0",
        ),
        (
            "Duitku, a callback",
            hmac_sha256(duitku, &[b"DXXXX", b"40000", b"ORDER123"]),
            "48aed82d03914dc87da05226fd6c60b89f9a28ba81089e347e4c1de6552e2bfd",
        ),
        (
            "Duitku, a callback of version 2",
            hmac_sha256(
                duitku,
                &[
                    b"DXXXX",
                    b"100000",
                    b"TU-20261220-8F3K2Q",
                    b"DXXXXS875LXXXX32IJZ7",
                    b"NQ",
                    b"00",
                    b"NQ26122010301234567",
                ],
            ),
            "d0efa597e6686202e26354aab661e6ae8898085783a44b97e01124e184121e67",
        ),
        (
            "OxaPay, a callback",
            hmac_sha512("mk", br#"{"track_id":"1","status":"Paid"}"#),
            "e5dda149f207cec56eb2ffcf666d74b3fc37b0b6ff982a0cb918450dcb03225b4b948f0a8524ca21e9ebf51a379bf7004123576c26a234285b763f74a7163711",
        ),
    ];
    match examples.iter().find(|(_, made, right)| made != right) {
        Some((name, ..)) => Err(name),
        None => Ok(examples.len()),
    }
}
