//! The address and the phone number that go to a payment provider (PAR-205, PAR-241).

use blance_common::{OrderId, UserId};
use blance_store::{Conn, places};
use blance_vault::Purpose;

use crate::adapter::Contact;
use crate::{PayError, mask};

/// What was given for this payment, and the account's user name. Empty after the account was erased.
pub(crate) fn order_contact(c: &Conn, id: OrderId) -> Result<Contact, PayError> {
    let sql = "SELECT o.contact_enc, u.username FROM orders o JOIN users u ON u.id = o.user_id WHERE o.id = ?1";
    let (sealed, name): (Option<Vec<u8>>, String) =
        c.prepare_cached(sql)?.query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let Some(sealed) = sealed else { return Ok(Contact::default()) };
    let text = c.open_sealed(Purpose::Customer, &places::order_contact(id), &sealed)?;
    let contact: Contact = serde_json::from_slice(text.expose()).map_err(|_| PayError::Internal)?;
    Ok(Contact { name, ..contact })
}

/// Takes what this customer gave out of an answer that repeats it, in whatever form our own checks had let it pass.
pub(crate) fn hide(contact: &Contact, text: &str) -> String {
    let phone = contact.phone.as_deref().unwrap_or_default();
    let mut text = text.to_owned();
    for (value, shown) in [
        (contact.email.as_str(), mask::email(&contact.email)),
        (phone, mask::phone(phone)),
        (phone.trim_start_matches('+'), mask::phone(phone)),
        (contact.name.as_str(), "***".to_owned()),
    ] {
        // Shorter ones would hide parts of ordinary words.
        if value.len() >= 4 {
            text = text.replace(value, &shown);
        }
    }
    text
}

/// The confirmed address of an account.
pub(crate) fn account_email(c: &Conn, user: UserId) -> Result<Option<String>, PayError> {
    let sql = "SELECT email_enc FROM users WHERE id = ?1 AND email_verified_at IS NOT NULL";
    let sealed: Option<Vec<u8>> = match c.prepare_cached(sql)?.query_row([user], |r| r.get(0)) {
        Err(rusqlite::Error::QueryReturnedNoRows) => None,
        sealed => sealed?,
    };
    let open = |sealed: Vec<u8>| c.open_sealed_text(Purpose::Customer, &places::user_email(user), &sealed);
    Ok(sealed.map(open).transpose()?.map(|email| email.expose().clone()))
}

/// PAR-205: at most 254 characters, letters, digits and the usual signs before one `@`, a real domain after it.
pub(crate) fn is_email(text: &str) -> bool {
    let Some((name, domain)) = text.split_once('@') else { return false };
    let label = |l: &str| {
        (1..=63).contains(&l.len())
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    text.len() <= 254
        && (1..=64).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b".!#$%&'*+/=?^_`{|}~-".contains(&b))
        && domain.contains('.')
        && domain.split('.').all(label)
}

/// `0812-3456-789` becomes `08123456789`; 7 to 15 digits, a `+` in front may stay.
pub(crate) fn phone_digits(text: &str) -> Option<String> {
    let compact: String = text.chars().filter(|c| !c.is_whitespace() && !"().-".contains(*c)).collect();
    let digits = compact.strip_prefix('+').unwrap_or(&compact);
    ((7..=15).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit())).then_some(compact)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn par_243_what_the_customer_gave_is_hidden_wherever_it_stands() {
        let contact = Contact {
            name: "budi_01".to_owned(),
            email: "b=u@example.com".to_owned(),
            phone: Some("+6591234567".to_owned()),
        };
        let hidden = hide(&contact, "budi_01 (b=u@example.com) at x6591234567x");
        assert_eq!(hidden, "*** (b***@example.com) at x***67x");
        assert_eq!(hide(&Contact::default(), "nothing to hide"), "nothing to hide");
    }

    #[test]
    fn par_205_addresses_and_phone_numbers_as_in_the_golden_file() {
        for (text, is_good) in [
            ("a@b.co", true),
            ("rina.putri+pay@mail.example.com", true),
            ("a@b", false),
            ("a b@c.co", false),
            ("a@-b.co", false),
            ("a@b..co", false),
            ("a@b@c.co", false),
            ("@b.co", false),
            ("", false),
        ] {
            assert_eq!(is_email(text), is_good, "{text}");
        }
        assert!(!is_email(&format!("{}@b.co", "x".repeat(65))));
        assert!(!is_email(&format!("a@{}co", "b.".repeat(130))));
        for (text, digits) in [
            ("0812-3456-789", Some("08123456789")),
            ("+62 812 3456 789", Some("+628123456789")),
            ("(021) 555.1234", Some("0215551234")),
            ("123456", None),
            ("1234567", Some("1234567")),
            ("", None),
            ("abc", None),
            ("+62812345678901234", None),
            ("08123456789+", None),
        ] {
            assert_eq!(phone_digits(text).as_deref(), digits, "{text}");
        }
    }
}
