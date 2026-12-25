//! Hides secrets and personal data in everything that is stored or logged about a payment (PAR-223, PAR-243).
//!
//! An operator must still be able to recognise things, so an address keeps its first letter and its domain, a phone
//! number its last two digits. Numbers of orders and transactions stay whole.

use serde_json::Value;

/// The most characters of one stored message.
const MOST: usize = 20_000;

/// What a field holds, by its name.
enum Holds {
    Secret,
    Email,
    Phone,
    Name,
    /// A number that is needed whole and is nobody's secret.
    Number,
    /// An amount or a time.
    Quantity,
    Anything,
}

fn holds(field: &str) -> Holds {
    match field.to_ascii_lowercase().as_str() {
        "authorization"
        | "token"
        | "access_token"
        | "signature"
        | "hmac"
        | "x-callback-signature"
        | "x-duitku-signature"
        | "api_key"
        | "private_key"
        | "merchant_key"
        | "merchant_api_key"
        | "password"
        | "secret"
        | "key"
        | "cookie" => Holds::Secret,
        "email" | "customer_email" => Holds::Email,
        "phone" | "customer_phone" | "phonenumber" => Holds::Phone,
        "customer_name" | "customername" | "customervaname" | "sender_address" => Holds::Name,
        "reference" | "merchant_ref" | "merchantorderid" | "order_id" | "track_id" | "tx_hash" | "publisherorderid" => {
            Holds::Number
        }
        "issuercode" | "paymentcode" | "settlementdate" | "date" | "value" | "stable_total" => Holds::Quantity,
        name if ["amount", "fee", "_value", "_at", "_time"].iter().any(|part| name.contains(part)) => Holds::Quantity,
        _ => Holds::Anything,
    }
}

/// The same message without anything that must not be kept.
pub(crate) fn mask(value: &Value) -> Value {
    match value {
        Value::Object(fields) => Value::Object(fields.iter().map(|(name, v)| (name.clone(), field(name, v))).collect()),
        Value::Array(items) => Value::Array(items.iter().map(mask).collect()),
        Value::String(text) => scrub(text).into(),
        other => other.clone(),
    }
}

fn field(name: &str, value: &Value) -> Value {
    let is_empty = matches!(value, Value::Null) || value.as_str().is_some_and(str::is_empty);
    if is_empty {
        return value.clone();
    }
    let text = || value.as_str().map_or_else(|| value.to_string(), str::to_owned);
    match holds(name) {
        Holds::Secret | Holds::Name => "***".into(),
        Holds::Email => email(&text()).into(),
        Holds::Phone => phone(&text()).into(),
        Holds::Number if is_number_like(&text()) => value.clone(),
        Holds::Quantity if crate::number::Decimal::read(value).is_some() => value.clone(),
        Holds::Number | Holds::Quantity | Holds::Anything => mask(value),
    }
}

/// Letters, digits and hyphens: a number of an order or a transfer, and not a sentence that somebody put in its place.
fn is_number_like(text: &str) -> bool {
    text.len() <= 100 && text.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

/// A message as it is stored: masked, always valid JSON, at most 20.000 characters.
pub(crate) fn stored(value: &Value) -> String {
    let text = mask(value).to_string();
    if text.chars().nth(MOST).is_none() { text } else { cut(&text, MOST).to_string() }
}

/// A part of a larger message. One that is too long becomes a text with its beginning, so that the rest still fits.
pub(crate) fn short(value: &Value) -> Value {
    let text = mask(value).to_string();
    if text.chars().nth(MOST / 2).is_none() { value.clone() } else { cut(&text, MOST - 2_000) }
}

/// The beginning of a text that takes at most so many characters as JSON, where a quotation mark takes two.
fn cut(text: &str, most: usize) -> Value {
    text.chars().take(most / 2 - 1).collect::<String>().into()
}

/// A part of a message for the log: it comes from outside, so it is short, has no surprises and shows no person.
pub(crate) fn shown(text: &str) -> String {
    let begin: String = text.chars().take(200).collect();
    scrub(&begin).chars().filter(|c| c.is_ascii_alphanumeric() || "-_".contains(*c)).take(40).collect()
}

/// `rina@example.com` becomes `r***@example.com`.
pub(crate) fn email(address: &str) -> String {
    match address.split_once('@') {
        Some((name, domain)) => format!("{}***@{domain}", name.chars().next().unwrap_or('*')),
        None => "***".to_owned(),
    }
}

/// `0812-3456-789` becomes `***89`.
pub(crate) fn phone(number: &str) -> String {
    let digits: Vec<char> = number.chars().filter(char::is_ascii_digit).collect();
    let last: String = digits.iter().skip(digits.len().saturating_sub(2)).collect();
    if last.is_empty() { String::new() } else { format!("***{last}") }
}

/// Hides what looks like a secret, an address or a phone number inside a sentence, for example an error of a provider.
pub(crate) fn scrub(text: &str) -> String {
    // Everything that `contact::is_email` lets into an address.
    let belongs = |c: char| c.is_ascii_alphanumeric() || ".!#$%&'*+/=?^_`{|}~-@".contains(c);
    let mut before = String::new();
    each_word(text, belongs, |word| {
        let hidden = if before == "bearer" { "***".to_owned() } else { scrub_word(word, &before) };
        before = word.to_ascii_lowercase();
        hidden
    })
}

/// Replaces every run of characters that belong together; the gaps stay.
fn each_word(text: &str, belongs: impl Fn(char) -> bool, mut replace: impl FnMut(&str) -> String) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        let end = rest.find(|c| !belongs(c)).unwrap_or(rest.len());
        if end > 0 {
            out.push_str(&replace(&rest[..end]));
        }
        let tail = &rest[end..];
        let gap = tail.find(&belongs).unwrap_or(tail.len());
        out.push_str(&tail[..gap]);
        rest = &tail[gap..];
    }
    out
}

/// `before` is the word in front of it: `Rp 10000000` is no phone number.
fn scrub_word(word: &str, before: &str) -> String {
    // Where there is no address, signs such as `=` and `/` are gaps between words.
    let parts = |text: &str| {
        each_word(text, |c| c.is_ascii_alphanumeric() || "._%+-~".contains(c), |part| scrub_part(part, before))
    };
    let (mut out, mut rest) = (String::with_capacity(word.len()), word);
    while let Some((name, after)) = rest.split_once('@') {
        let end = after.find(|c: char| !(c.is_ascii_alphanumeric() || ".-".contains(c))).unwrap_or(after.len());
        if name.is_empty() || !after[..end].contains('.') {
            out.push_str(&parts(name));
            out.push('@');
            rest = after;
        } else {
            out.push_str(&email(&rest[..=name.len() + end]));
            rest = &after[end..];
        }
    }
    out + &parts(rest)
}

fn scrub_part(part: &str, before: &str) -> String {
    let bare = part.trim_end_matches('.');
    let hidden = if bare.len() >= 32 && bare.bytes().all(|b| b.is_ascii_hexdigit()) {
        "<hex>".to_owned()
    } else if ["sk-", "blc_"].iter().any(|start| bare.starts_with(start)) && bare.len() > 12 {
        "***".to_owned()
    } else if !["rp", "idr", "amount"].contains(&before) && is_phone(bare) {
        phone(bare)
    } else {
        bare.to_owned()
    };
    hidden + &part[bare.len()..]
}

/// 7 to 15 digits, as `contact::phone_digits` takes them, or with hyphens and points between, when it begins like a phone
/// number. With letters it is the number of an order or a payment, and `100.000.000` is an amount.
fn is_phone(word: &str) -> bool {
    let bare = word.trim_start_matches('+');
    let digits = bare.bytes().filter(u8::is_ascii_digit).count();
    if digits == bare.len() {
        return (7..=15).contains(&digits);
    }
    (9..=15).contains(&digits)
        && bare.bytes().all(|b| b.is_ascii_digit() || b".-".contains(&b))
        && (word.starts_with('+') || ["08", "02"].iter().any(|start| bare.starts_with(start)))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use serde_json::json;

    use super::*;

    #[test]
    fn par_243_masks_as_in_the_golden_file() {
        assert_eq!(email("rina@example.com"), "r***@example.com");
        assert_eq!(phone("0812-3456-789"), "***89");
        assert_eq!(scrub("Bearer abcdef123456 to rina@example.com"), "Bearer *** to r***@example.com");
        assert_eq!((email("nobody").as_str(), phone("-").as_str()), ("***", ""));
    }

    #[test]
    fn par_223_a_stored_message_keeps_its_numbers_and_loses_its_people() {
        let hash = "ab".repeat(32);
        let message = json!({
            "reference": "DEV-T081234567890", "merchant_ref": "TU-20261223-7K3QF9", "customer_name": "Rina Putri",
            "customer_email": "rina@example.com", "customer_phone": "081234567890", "signature": hash, "amount": 100_000,
            "email": "", "note": format!("call +6281234567890 or budi@example.com, key {hash}."),
            "txs": [{"tx_hash": hash, "sender_address": "TSenderExample"}], "order_id": {"email": "x@example.com"}, "track_id": "call dewi@example.com",
        });
        let text = stored(&message);
        for gone in ["Rina", "rina@", "budi@", "dewi@", "x@", "\"081234567890\"", "+62812", "TSender"] {
            assert!(!text.contains(gone), "{gone} in {text}");
        }
        assert_eq!(text.matches(&hash).count(), 1, "only the number of the transfer: {text}");
        for kept in ["DEV-T081234567890", "TU-20261223-7K3QF9", "r***@example.com", "***90", "100000", "\"email\":\"\""]
        {
            assert!(text.contains(kept), "{kept} in {text}");
        }
    }

    #[test]
    fn par_223_a_long_message_is_cut_and_stays_valid_json() {
        for sign in ["x ", "\" ", "\\", "\u{1}", "\u{e9}"] {
            let long = json!({"note": sign.repeat(30_000)});
            let text = stored(&long);
            assert!(text.chars().count() <= 20_000 && text.chars().count() > 9_000, "{sign:?}: {}", text.len());
            assert!(serde_json::from_str::<Value>(&text).is_ok(), "{sign:?}");
            let inside = stored(&json!({"reference": "T1", "message": short(&long)}));
            assert_eq!(serde_json::from_str::<Value>(&inside).unwrap()["reference"], "T1", "{sign:?}");
        }
        assert_eq!(short(&json!({"a": 1})), json!({"a": 1}));
    }

    #[test]
    fn par_243_phone_numbers_are_hidden_and_other_numbers_stay() {
        for (text, hidden) in [
            ("The data 8123456789 / budi.santoso'99@example.com was", "The data ***89 / b***@example.com was"),
            ("0215551234, +6591234567.", "***34, ***67."),
            ("0812-3456-7890 0812.3456.7890", "***90 ***90"),
            ("siti!aminah@example.com", "s***@example.com"),
            ("a=1&email=rina@example.com&phone=081234567890", "a***@example.com&phone=***90"),
            ("https://pay.example/x?phone=081234567890", "https://pay.example/x?phone=***90"),
            ("TU-20261223-7K3QF9 DEV-T081234567890", "TU-20261223-7K3QF9 DEV-T081234567890"),
            ("Rp 10000000, amount 10000000, Rp 100.000.000", "Rp 10000000, amount 10000000, Rp 100.000.000"),
            ("HTTP 500 at 2026-12-23 for 0.123456789", "HTTP 500 at 2026-12-23 for 0.123456789"),
        ] {
            assert_eq!(scrub(text), hidden);
            assert_eq!(scrub(hidden), hidden, "twice is the same as once");
        }
        let many = "x=a@b.co=".repeat(200_000);
        assert!(!scrub(&many).contains("a@"), "as long as an answer may be");
        assert_eq!(scrub("@one a@b @081234567890"), "@one a@b @***90");
        let kept = json!({"amount": "10000000", "issuerCode": "93600014", "paid_at": "1797750000", "fee_customer": "1000000.00"});
        assert_eq!(mask(&kept), kept);
        assert_eq!(mask(&json!({"amount": "call 081234567890"})), json!({"amount": "call ***90"}));
        assert_eq!(shown(&format!("rina@example.com 081234567890 {}", "x".repeat(500))).len(), 40);
        assert!(!shown("rina@example.com 081234567890").contains("rina"));
    }

    #[test]
    fn keys_of_our_customers_are_hidden_in_sentences() {
        assert_eq!(scrub("bad key sk-blc-7Kq2mZ0aBcDeFgHi"), "bad key ***");
        assert_eq!(scrub("Rp 100.000, https://pay.example/x?y=1"), "Rp 100.000, https://pay.example/x?y=1");
    }

    proptest! {
        #[test]
        fn no_address_survives_in_any_sentence(before in "[ -~]{0,20}[ ,:]", name in "[a-z]{3,10}", after in "[ ,:][ -~]{0,20}") {
            prop_assume!(!before.contains('@'));
            let hidden = scrub(&format!("{before}{name}@example.com{after}"));
            let whole = format!("{name}@example.com");
            prop_assert!(!hidden.contains(&whole), "{}", hidden);
        }
    }
}
