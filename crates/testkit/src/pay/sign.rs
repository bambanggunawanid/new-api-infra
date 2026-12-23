//! The providers' signatures, written down independently of the code under test. Lower-case hex.

use data_encoding::HEXLOWER;
use hmac::{Hmac, KeyInit as _, Mac as _};
use md5::Md5;
use sha2::{Digest as _, Sha256, Sha512};

fn hmac_sha256(key: &str, message: &[u8]) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes()).expect("a key of any length works");
    mac.update(message);
    HEXLOWER.encode(&mac.finalize().into_bytes())
}

/// Tripay, `signature` of a new payment: merchant code, order number and amount.
pub fn tripay_request(private_key: &str, merchant_code: &str, order: &str, amount: i64) -> String {
    hmac_sha256(private_key, format!("{merchant_code}{order}{amount}").as_bytes())
}

/// Tripay, header `X-Callback-Signature`: the bytes of the body.
pub fn tripay_callback(private_key: &str, body: &[u8]) -> String {
    hmac_sha256(private_key, body)
}

/// Duitku, header `x-duitku-signature`. Version 2 adds the SHA-256 of the exact body.
pub fn duitku_request(api_key: &str, merchant_code: &str, timestamp: &str, body: &[u8], version: u8) -> String {
    let hash = if version == 2 { HEXLOWER.encode(&Sha256::digest(body)) } else { String::new() };
    hmac_sha256(api_key, format!("{merchant_code}{timestamp}{hash}").as_bytes())
}

/// Duitku, field `signature` of a callback. `field` gives the value of a field; version 2 signs four more of them.
pub fn duitku_callback(api_key: &str, field: impl Fn(&str) -> String, version: u8) -> String {
    let mut names = vec!["merchantCode", "amount", "merchantOrderId"];
    if version == 2 {
        names.extend(["reference", "paymentCode", "resultCode", "publisherOrderId"]);
    }
    hmac_sha256(api_key, names.into_iter().map(field).collect::<String>().as_bytes())
}

/// Duitku's old signature of a callback (MD5, 32 characters). It must be refused.
pub fn duitku_callback_md5(api_key: &str, merchant_code: &str, amount: &str, order: &str) -> String {
    HEXLOWER.encode(&Md5::digest(format!("{merchant_code}{amount}{order}{api_key}")))
}

/// Duitku, field `signature` of a status question.
pub fn duitku_status(api_key: &str, merchant_code: &str, order: &str) -> String {
    hmac_sha256(api_key, format!("{merchant_code}{order}").as_bytes())
}

/// OxaPay, header `HMAC`: HMAC-SHA512 over the bytes of the body.
pub fn oxapay_callback(merchant_key: &str, body: &[u8]) -> String {
    let mut mac = Hmac::<Sha512>::new_from_slice(merchant_key.as_bytes()).expect("a key of any length works");
    mac.update(body);
    HEXLOWER.encode(&mac.finalize().into_bytes())
}
