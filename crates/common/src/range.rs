use std::net::{IpAddr, Ipv4Addr};

use ipnet::{IpNet, Ipv4Net, Ipv6Net};

/// Reads one address or range as a customer types it. IPv4 written as IPv6 becomes IPv4, as our own proxy reports it. Written
/// out again it is the one form in which a key keeps it.
pub fn ip_range(text: &str) -> Result<IpNet, String> {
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

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn net(text: &str) -> String {
        ip_range(text).map_or_else(|error| error, |net| net.to_string())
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

    proptest! {
        #[test]
        fn any_text_can_be_typed_as_an_address(text in "\\PC{0,80}") {
            if let Ok(net) = ip_range(&text) {
                // What was stored reads back as the same.
                prop_assert_eq!(ip_range(&net.to_string()), Ok(net));
            }
        }
    }
}
