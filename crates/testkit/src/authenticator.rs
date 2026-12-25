use blance_common::Ms;
use data_encoding::BASE32_NOPAD;
use hmac::{Hmac, KeyInit as _, Mac as _};
use sha1::Sha1;

/// What an authenticator app shows at a moment for a secret as our set-up pages print it: RFC 6238, 6 digits, 30 seconds.
/// Written apart from the code it tests.
pub fn authenticator_code(secret: &str, now: Ms) -> String {
    let secret: String = secret.chars().filter(|c| !c.is_whitespace()).collect();
    let secret = BASE32_NOPAD.decode(secret.as_bytes()).expect("the secret is base32");
    let mut mac = Hmac::<Sha1>::new_from_slice(&secret).expect("any length is accepted");
    mac.update(&(now.get().div_euclid(30_000)).to_be_bytes());
    let hash = mac.finalize().into_bytes();
    let at = usize::from(hash[19] & 0x0f);
    let number = u32::from_be_bytes([hash[at] & 0x7f, hash[at + 1], hash[at + 2], hash[at + 3]]);
    format!("{:06}", number % 1_000_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_shows_what_the_rfc_says() {
        let secret = "GEZD GNBV GY3T QOJQ GEZD GNBV GY3T QOJQ";
        assert_eq!(authenticator_code(secret, Ms::new(59_000)), "287082");
        assert_eq!(authenticator_code(secret, Ms::new(1_111_111_109_000)), "081804");
    }
}
