//! Checks of what somebody typed about a key, with the sentences of PAR-054.

use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr};

use blance_common::{Ms, Zone};
use blance_money::{MAX_AMOUNT, Micros};
use blance_shapes::CapPeriod;
use blance_store::Tx;
use ipnet::{IpNet, Ipv4Net, Ipv6Net};

use super::Field;
use crate::house::text::plain;

const NAME: usize = 50;
const MODELS: usize = 200;
const ADDRESSES: usize = 50;

/// PAR-051: 1 to 50 characters.
pub(crate) fn name(text: &str) -> Result<String, Field> {
    let text = plain(text);
    if text.is_empty() {
        return Err(Field::new("name", "Give the key a name."));
    }
    if text.chars().count() > NAME || text.chars().any(char::is_control) {
        return Err(Field::new("name", "Use a name of up to 50 characters."));
    }
    Ok(text)
}

pub(crate) fn check_cap(cap: Micros) -> Result<(), Field> {
    if !cap.is_positive() {
        Err(Field::new("cap", "Enter a larger cap."))
    } else if cap > MAX_AMOUNT {
        Err(Field::new("cap", "That cap is too large. Enter a smaller amount."))
    } else {
        Ok(())
    }
}

/// `known`: the models the key had before. An old key may name one that is gone; it stays, so the key does not get wider.
pub(crate) fn models(tx: &Tx, list: &[String], known: &[String]) -> Result<Vec<String>, Field> {
    let list: BTreeSet<&str> = list.iter().map(|m| m.trim()).filter(|m| !m.is_empty()).collect();
    if list.is_empty() {
        return Err(Field::new("models", "Pick at least one model, or allow all models."));
    }
    if list.len() > MODELS {
        return Err(Field::new("models", "Pick at most 200 models, or allow all models."));
    }
    let catalogue = tx.catalogue();
    let is_known = |slug: &str| catalogue.model(slug).is_some() || known.iter().any(|m| m == slug);
    if let Some(unknown) = list.iter().find(|slug| !is_known(slug)) {
        let shown: String = unknown.chars().take(100).collect();
        return Err(Field::new("models", format!("There is no model with the name {shown}.")));
    }
    Ok(list.into_iter().map(str::to_owned).collect())
}

/// PAR-053: a typing error is found when the key is saved, not when its requests are refused.
pub(crate) fn addresses(list: &[String]) -> Result<Vec<String>, Field> {
    let lines: Vec<&str> = list.iter().map(|a| a.trim()).filter(|a| !a.is_empty()).collect();
    if lines.is_empty() {
        return Err(Field::new("addresses", "Enter at least one address, or allow all addresses."));
    }
    if lines.len() > ADDRESSES {
        return Err(Field::new("addresses", "Enter at most 50 addresses or ranges."));
    }
    let nets = lines.into_iter().map(network).collect::<Result<BTreeSet<_>, _>>();
    let nets = nets.map_err(|says| Field::new("addresses", says))?;
    Ok(nets.into_iter().map(|net| net.to_string()).collect())
}

/// Reads one address or range as a customer types it. IPv4 written as IPv6 becomes IPv4, as our own proxy reports it.
pub fn network(text: &str) -> Result<IpNet, String> {
    let shown: String = text.chars().take(60).collect();
    let wrong = || format!("{shown} is not an address. Write 203.0.113.7 or a range such as 203.0.113.0/24.");
    let net = match text.parse::<IpNet>() {
        Ok(net) => net,
        Err(_) => IpNet::from(text.parse::<IpAddr>().map_err(|_| wrong())?),
    };
    let net = match net {
        IpNet::V6(v6) => match (v6.addr().to_ipv4_mapped(), v6.prefix_len().checked_sub(96)) {
            (Some(v4), Some(prefix)) => IpNet::V4(Ipv4Net::new(v4, prefix).map_err(|_| wrong())?),
            _ => IpNet::V6(v6),
        },
        v4 => v4,
    };
    match net.trunc() {
        IpNet::V4(v4) if v4.prefix_len() < 8 => Err(format!("{shown} is too wide. Use /8 or a smaller range.")),
        IpNet::V6(v6) if v6.prefix_len() < 32 => Err(format!("{shown} is too wide. Use /32 or a smaller range.")),
        IpNet::V6(v6) if is_mapped(v6) => Err(wrong()),
        net => Ok(net),
    }
}

/// A range that holds the IPv4 addresses in their IPv6 form would never match: we compare them as IPv4.
fn is_mapped(net: Ipv6Net) -> bool {
    Ipv6Net::new(Ipv4Addr::UNSPECIFIED.to_ipv6_mapped(), 96).is_ok_and(|mapped| net.contains(&mapped))
}

pub(crate) fn expires(at: Ms, now: Ms) -> Result<Ms, Field> {
    if at > now { Ok(at) } else { Err(Field::new("expires_at", "Choose a date in the future, or leave it empty.")) }
}

/// The moment a key ends whose last day is `date` (`2026-12-31`): the key works to the end of that day in the account's
/// zone (PAR-053). `None`: not a date.
pub fn expiry(zone: &Zone, date: &str) -> Option<Ms> {
    let date = date.trim();
    let is_date = date.len() == 10
        && date.bytes().enumerate().all(|(at, b)| if at == 4 || at == 7 { b == b'-' } else { b.is_ascii_digit() });
    if !is_date {
        return None;
    }
    // Zones reach from UTC-12 to UTC+14, so one of these two moments falls on that day everywhere.
    [format!("{date}T11:59:00Z"), format!("{date}T00:00:00Z")].iter().find_map(|text| {
        let at = Ms::parse(text)?;
        let day = zone.civil(at);
        (format!("{:04}-{:02}-{:02}", day.year, day.month, day.day) == date).then(|| zone.day_start_plus(at, 1))
    })
}

/// Whether a new cap can let more be spent than the old one: it is higher, or it starts again more often.
pub(crate) fn more_cap(old: (Micros, CapPeriod), new: (Micros, CapPeriod)) -> bool {
    let length = |period| match period {
        CapPeriod::Day => 0,
        CapPeriod::Week => 1,
        CapPeriod::Month => 2,
        CapPeriod::Total => 3,
    };
    new.0 > old.0 || length(new.1) < length(old.1)
}

/// Whether a new list of models allows something the old one did not.
pub(crate) fn more_models(old: Option<&[String]>, new: Option<&[String]>) -> bool {
    match (old, new) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(old), Some(new)) => new.iter().any(|model| !old.contains(model)),
    }
}

/// The same for addresses: each new range must lie inside an old one.
pub(crate) fn more_addresses(old: Option<&[String]>, new: Option<&[String]>) -> bool {
    let nets = |list: &[String]| list.iter().filter_map(|text| network(text).ok()).collect::<Vec<IpNet>>();
    match (old, new) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(old), Some(new)) => {
            let old = nets(old);
            nets(new).iter().any(|net| !old.iter().any(|o| o.contains(net)))
        }
    }
}

/// The same for the end of a key.
pub(crate) fn later_end(old: Option<Ms>, new: Option<Ms>) -> bool {
    match (old, new) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(old), Some(new)) => new > old,
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn net(text: &str) -> String {
        network(text).map_or_else(|error| error, |net| net.to_string())
    }

    #[test]
    fn par_053_addresses_are_checked_and_written_one_way() {
        for (typed, stored) in [
            ("203.0.113.7", "203.0.113.7/32"),
            ("203.0.113.99/24", "203.0.113.0/24"),
            ("::ffff:203.0.113.7", "203.0.113.7/32"),
            ("::ffff:203.0.113.0/120", "203.0.113.0/24"),
            ("2001:DB8::1", "2001:db8::1/128"),
            ("2001:db8:1:2:3::/64", "2001:db8:1:2::/64"),
            ("10.0.0.0/8", "10.0.0.0/8"),
        ] {
            assert_eq!(net(typed), stored, "{typed}");
        }
        for (typed, says) in [
            ("203.0.113", "is not an address"),
            ("203.0.113.0/33", "is not an address"),
            ("example.com", "is not an address"),
            ("0.0.0.0/0", "is too wide. Use /8"),
            ("8.0.0.0/7", "is too wide. Use /8"),
            ("2001::/16", "is too wide. Use /32"),
            ("::ffff:0:0/90", "is not an address"),
        ] {
            assert!(net(typed).contains(says), "{typed}: {}", net(typed));
        }
    }

    #[test]
    fn par_053_a_key_works_to_the_end_of_its_last_day_in_every_zone() {
        let end = |zone: &str, date: &str| expiry(&Zone::parse(zone).unwrap(), date).map(Ms::rfc3339);
        assert_eq!(end("Asia/Jakarta", "2026-12-31").as_deref(), Some("2026-12-31T17:00:00.000Z"));
        assert_eq!(end("Pacific/Kiritimati", "2026-12-31").as_deref(), Some("2026-12-31T10:00:00.000Z"));
        assert_eq!(end("Pacific/Pago_Pago", "2026-12-31").as_deref(), Some("2027-01-01T11:00:00.000Z"));
        for wrong in ["", "2026-2-3", "2026-02-31", "31-12-2026", "tomorrow", "2026-12-31T"] {
            assert_eq!(end("Asia/Jakarta", wrong), None, "{wrong}");
        }
    }

    #[test]
    fn more_is_told_from_less() {
        let list = |items: &[&str]| Some(items.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>());
        let (low, high) = (Micros::rupiah(1), Micros::rupiah(2));
        assert!(more_cap((low, CapPeriod::Day), (high, CapPeriod::Day)));
        assert!(more_cap((high, CapPeriod::Month), (low, CapPeriod::Day)), "it may come 31 times a month");
        assert!(!more_cap((high, CapPeriod::Month), (low, CapPeriod::Total)));
        let more = |old: Option<Vec<String>>, new: Option<Vec<String>>| more_models(old.as_deref(), new.as_deref());
        assert!(!more(None, list(&["a"])) && !more(list(&["a", "b"]), list(&["b"])) && !more(None, None));
        assert!(more(list(&["a"]), None) && more(list(&["a"]), list(&["a", "b"])));
        let more = |old: Option<Vec<String>>, new: Option<Vec<String>>| more_addresses(old.as_deref(), new.as_deref());
        assert!(!more(list(&["10.0.0.0/8"]), list(&["10.1.0.0/16", "10.2.2.2/32"])));
        assert!(more(list(&["10.0.0.0/16"]), list(&["10.0.0.0/8"])) && more(list(&["10.0.0.0/16"]), None));
        assert!(more(list(&["10.0.0.0/8"]), list(&["2001:db8::/64"])));
        let (a, b) = (Some(Ms::new(1)), Some(Ms::new(2)));
        assert!(later_end(a, b) && later_end(a, None) && !later_end(b, a) && !later_end(None, a) && !later_end(a, a));
    }

    #[test]
    fn par_054_every_sentence_is_said() {
        assert_eq!(name("  my-app ").unwrap(), "my-app");
        assert_eq!(name(" ").unwrap_err().says, "Give the key a name.");
        assert_eq!(name(&"x".repeat(51)).unwrap_err().says, "Use a name of up to 50 characters.");
        assert!(name("a\u{0}b").is_err() && name(&"ü".repeat(50)).is_ok());
        assert_eq!(check_cap(Micros::ZERO).unwrap_err().says, "Enter a larger cap.");
        assert_eq!(
            check_cap(Micros::new(MAX_AMOUNT.get() + 1)).unwrap_err().says,
            "That cap is too large. Enter a smaller amount."
        );
        assert!(check_cap(Micros::new(1)).is_ok() && check_cap(MAX_AMOUNT).is_ok());
        assert_eq!(addresses(&[" ".to_owned()]).unwrap_err().name, "addresses");
        assert!(addresses(&vec!["10.0.0.1".to_owned(); 51]).is_err());
        assert_eq!(
            expires(Ms::new(5), Ms::new(5)).unwrap_err().says,
            "Choose a date in the future, or leave it empty."
        );
    }

    proptest! {
        #[test]
        fn any_text_can_be_typed_as_an_address(text in "\\PC{0,80}") {
            if let Ok(net) = network(&text) {
                // What was stored reads back as the same.
                prop_assert_eq!(network(&net.to_string()), Ok(net));
            }
        }
    }
}
