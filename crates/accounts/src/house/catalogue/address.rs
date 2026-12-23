use std::net::IpAddr;

use url::{Host, Url};

use crate::house::Field;

/// Checks the address of a provider (accounts.md 9.2): https and a public host. What a name leads to is checked again by
/// the relay at every connection. `loopback`: a test build may use plain http on this machine.
pub(super) fn check(text: &str, loopback: bool) -> Result<String, Field> {
    let wrong = |says: &str| Field::new("base_url", says);
    let text = text.trim().trim_end_matches('/');
    let url = Url::parse(text).map_err(|_| wrong("Write a full address, such as https://api.example.com."))?;
    let host = url.host().ok_or_else(|| wrong("Write a full address, such as https://api.example.com."))?;
    if !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() {
        return Err(wrong("Leave out user names, ? and #. The key has its own field."));
    }
    let ip = match host {
        Host::Ipv4(ip) => Some(IpAddr::V4(ip)),
        Host::Ipv6(ip) => Some(IpAddr::V6(ip).to_canonical()),
        Host::Domain(_) => None,
    };
    if loopback && ip.is_some_and(|ip| ip.is_loopback()) && matches!(url.scheme(), "http" | "https") {
        return Ok(text.to_owned());
    }
    if url.scheme() != "https" {
        return Err(wrong("The address must begin with https://."));
    }
    let is_public = match (ip, host) {
        (Some(ip), _) => is_public(ip),
        (None, Host::Domain(name)) => {
            let name = name.trim_end_matches('.').to_lowercase();
            let inside = [".local", ".internal", ".localhost", ".lan", ".home.arpa"];
            name.contains('.') && !inside.iter().any(|end| name.ends_with(end))
        }
        _ => false,
    };
    if is_public && text.len() <= 300 { Ok(text.to_owned()) } else { Err(wrong("This address is not public.")) }
}

/// Whether two addresses have the same scheme, host and port.
pub(super) fn is_same_host(one: &str, other: &str) -> bool {
    let origin = |text: &str| Url::parse(text).ok().map(|url| url.origin());
    origin(one).is_some_and(|one| one.is_tuple() && Some(one) == origin(other))
}

fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !(ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_unspecified()
                || ip.is_documentation()
                || a == 0
                || a >= 224
                || (a == 100 && (64..128).contains(&b))
                || (a == 192 && b == 0 && c == 0)
                || (a == 198 && (b == 18 || b == 19)))
        }
        IpAddr::V6(ip) => ip.segments()[0] & 0xe000 == 0x2000 && !ip.segments().starts_with(&[0x2001, 0xdb8]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn security_1_a_provider_is_https_and_public() {
        let good = |text: &str| check(text, false).ok();
        assert_eq!(good(" https://api.example.com/v1/ ").as_deref(), Some("https://api.example.com/v1"));
        assert_eq!(good("https://8.8.8.8").as_deref(), Some("https://8.8.8.8"));
        for wrong in [
            "",
            "api.example.com",
            "http://api.example.com",
            "ftp://api.example.com",
            "https://key@api.example.com",
            "https://api.example.com?key=1",
            "https://api.example.com#x",
            "https://localhost",
            "https://core.internal",
            "https://printer.local.",
            "https://127.0.0.1",
            "https://2130706433",
            "https://10.0.0.1",
            "https://169.254.169.254",
            "https://100.64.0.1",
            "https://[::1]",
            "https://[::ffff:10.0.0.1]",
            "https://[fd00::1]",
            "https://0.0.0.0",
        ] {
            assert!(check(wrong, false).is_err(), "{wrong}");
        }
        assert!(is_same_host("https://API.example.com", "https://api.example.com:443/v1"));
        for other in ["https://api.example.com:8443", "http://api.example.com", "https://example.com", "x"] {
            assert!(!is_same_host("https://api.example.com", other), "{other}");
        }
        assert!(check("http://127.0.0.1:8080", true).is_ok());
        assert!(check("http://10.0.0.1:8080", true).is_err() && check("http://api.example.com", true).is_err());
    }
}
