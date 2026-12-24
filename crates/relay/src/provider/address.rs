//! Where requests to a provider may go. An operator types the address, and a name can point anywhere: into our own
//! network, for example. So the address a name resolves to is checked every time a connection is made.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use url::{Host, Url};

/// The address of a provider, taken apart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    pub is_https: bool,
    pub host: String,
    pub port: u16,
    /// What stands before `/v1/…` or `/chat/…`, without a slash at the end.
    pub root: String,
}

/// Why an address cannot be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum BadAddress {
    #[error("the address is not a full one such as https://api.example.com")]
    Unreadable,
    #[error("the address must begin with https")]
    NotHttps,
}

impl Target {
    /// Reads `providers.base_url`. Plain http is only for tests, where providers are on this machine.
    pub fn parse(base: &str, trust_this_machine: bool) -> Result<Self, BadAddress> {
        let url = Url::parse(base.trim()).map_err(|_| BadAddress::Unreadable)?;
        let is_https = match url.scheme() {
            "https" => true,
            "http" if trust_this_machine => false,
            "http" => return Err(BadAddress::NotHttps),
            _ => return Err(BadAddress::Unreadable),
        };
        let host = match url.host().ok_or(BadAddress::Unreadable)? {
            Host::Domain(name) => name.to_owned(),
            Host::Ipv4(ip) => ip.to_string(),
            Host::Ipv6(ip) => ip.to_string(),
        };
        if !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() {
            return Err(BadAddress::Unreadable);
        }
        let port = url.port_or_known_default().ok_or(BadAddress::Unreadable)?;
        Ok(Self { is_https, host, port, root: url.path().trim_end_matches('/').to_owned() })
    }

    /// The beginning of every address there: `https://host` or `https://host:port`.
    pub fn origin(&self) -> String {
        let (scheme, usual) = if self.is_https { ("https", 443) } else { ("http", 80) };
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        if self.port == usual { format!("{scheme}://{host}") } else { format!("{scheme}://{host}:{}", self.port) }
    }

    /// The full address of an endpoint. `path` begins with `/v1/`.
    ///
    /// Makers write their address in two ways. Without a path it is the bare host. With one, an address of the OpenAI
    /// kind already names the version (`https://openrouter.ai/api/v1`), and one of Anthropic's kind does not
    /// (`https://api.deepseek.com/anthropic`).
    pub fn at(&self, path: &str, is_openai: bool) -> String {
        let has_version = self.root.ends_with("/v1") || (is_openai && !self.root.is_empty());
        let path = if has_version { path.strip_prefix("/v1").unwrap_or(path) } else { path };
        format!("{}{}{path}", self.origin(), self.root)
    }
}

/// Whether an address belongs to the public internet.
pub(crate) fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => is_public_v6(ip),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    let is_special = ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_multicast()
        || a == 0
        || a >= 240
        // Shared address space of internet providers; Tailscale uses it too.
        || (a == 100 && (64..128).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || (a == 198 && (18..20).contains(&b));
    !is_special
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    let [a, b, ..] = ip.segments();
    // Only the part that is given out for the internet, less what carries an IPv4 address inside (6to4, Teredo) and
    // what is reserved for books. IPv4-mapped forms, fc00::/7, fe80::/10 and 64:ff9b::/96 lie outside of it.
    (a & 0xe000) == 0x2000 && a != 0x2002 && !(a == 0x2001 && (b < 0x0200 || b == 0x0db8))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn security_1_no_address_inside_our_own_networks_is_public() {
        for private in [
            "127.0.0.1",
            "10.1.2.3",
            "172.30.2.20",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.9",
            "100.127.255.255",
            "0.0.0.0",
            "192.0.0.8",
            "198.18.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::",
            "::ffff:127.0.0.1",
            "::ffff:8.8.8.8",
            "::ffff:10.0.0.1",
            "fc00::1",
            "fd7a:115c:a1e0::1",
            "fe80::1",
            "64:ff9b::a00:1",
            "2002:a00:1::1",
            "2001:0:1::1",
            "2001:db8::1",
            "ff02::1",
        ] {
            assert!(!is_public(private.parse().unwrap()), "{private}");
        }
        for public in ["8.8.8.8", "100.63.1.1", "100.128.0.1", "172.15.0.1", "160.79.104.10", "2607:6bc0::10"] {
            assert!(is_public(public.parse().unwrap()), "{public}");
        }
    }

    #[test]
    fn an_address_is_taken_apart() {
        let target = Target::parse("https://api.example.com/", false).unwrap();
        assert_eq!((target.origin().as_str(), target.root.as_str()), ("https://api.example.com", ""));
        assert_eq!(Target::parse("http://127.0.0.1:9", false), Err(BadAddress::NotHttps));
        assert_eq!(Target::parse("http://127.0.0.1:9", true).unwrap().origin(), "http://127.0.0.1:9");
        let target = Target::parse("https://[2607:6bc0::10]:8443", false).unwrap();
        assert_eq!(target.origin(), "https://[2607:6bc0::10]:8443");
        for wrong in ["api.example.com", "ftp://a.b", "https://user@a.b", "https://a.b/?x=1", "https://"] {
            assert_eq!(Target::parse(wrong, true), Err(BadAddress::Unreadable), "{wrong}");
        }
    }

    #[test]
    fn both_ways_to_write_an_address_lead_to_the_endpoint() {
        for (base, is_openai, path, wanted) in [
            ("https://api.a.com", false, "/v1/messages", "https://api.a.com/v1/messages"),
            ("https://api.a.com/anthropic", false, "/v1/messages", "https://api.a.com/anthropic/v1/messages"),
            ("https://api.a.com/v1", false, "/v1/messages", "https://api.a.com/v1/messages"),
            ("https://api.o.com", true, "/v1/chat/completions", "https://api.o.com/v1/chat/completions"),
            ("https://api.o.com/v1/", true, "/v1/chat/completions", "https://api.o.com/v1/chat/completions"),
            ("https://o.ai/openai/v1", true, "/v1/models", "https://o.ai/openai/v1/models"),
            ("https://g.com/v1beta/openai", true, "/v1/embeddings", "https://g.com/v1beta/openai/embeddings"),
        ] {
            assert_eq!(Target::parse(base, false).unwrap().at(path, is_openai), wanted);
        }
    }
}
