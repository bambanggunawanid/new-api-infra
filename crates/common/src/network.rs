use std::fmt;
use std::net::{IpAddr, Ipv6Addr};

use http::HeaderMap;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A country as two capital letters. Unknown (`XX`) and Tor (`T1`) are not countries.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Country([u8; 2]);

impl Country {
    pub fn parse(text: &str) -> Option<Self> {
        let code: [u8; 2] = text.trim().as_bytes().try_into().ok()?;
        (code.iter().all(u8::is_ascii_uppercase) && &code != b"XX").then_some(Self(code))
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or_default()
    }
}

impl fmt::Display for Country {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl fmt::Debug for Country {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for Country {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Country {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).ok_or_else(|| D::Error::custom("not a country code such as ID"))
    }
}

/// Where a request came from, as our own proxy reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Network {
    pub ip: IpAddr,
    /// `None` when the edge did not know it. Rules that need a country do not pass then.
    pub country: Option<Country>,
    /// At most 200 characters, without control characters.
    pub user_agent: String,
    /// The edge's own id of the request, for support.
    pub ray: String,
}

/// The connection did not come from our proxy, or the proxy did not say for whom.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("this address only answers its own proxy")]
pub struct NotOurProxy;

impl Network {
    /// Reads what the proxy at `trusted` reports. Headers from anybody else are worth nothing (35-security.md 11).
    pub fn from_proxy(headers: &HeaderMap, peer: IpAddr, trusted: IpAddr) -> Result<Self, NotOurProxy> {
        if peer.to_canonical() != trusted.to_canonical() {
            return Err(NotOurProxy);
        }
        let ip: IpAddr = text(headers, "x-real-ip").parse().map_err(|_| NotOurProxy)?;
        Ok(Self {
            ip: ip.to_canonical(),
            country: Country::parse(text(headers, "cf-ipcountry")),
            user_agent: clean(text(headers, "user-agent"), 200),
            ray: clean(text(headers, "cf-ray"), 40),
        })
    }

    pub fn local() -> Self {
        Self { ip: IpAddr::V6(Ipv6Addr::LOCALHOST), country: None, user_agent: String::new(), ray: String::new() }
    }

    /// The part of the address that one person controls: an IPv4 address, or the first half of an IPv6 address.
    /// All limits count this.
    pub fn net(&self) -> String {
        net_of(self.ip)
    }
}

fn net_of(ip: IpAddr) -> String {
    match ip.to_canonical() {
        IpAddr::V4(ip) => ip.to_string(),
        IpAddr::V6(ip) => {
            let [a, b, c, d, ..] = ip.segments();
            format!("{}/64", Ipv6Addr::new(a, b, c, d, 0, 0, 0, 0))
        }
    }
}

fn text<'h>(headers: &'h HeaderMap, name: &str) -> &'h str {
    headers.get(name).and_then(|value| value.to_str().ok()).unwrap_or_default().trim()
}

fn clean(text: &str, most: usize) -> String {
    text.chars().filter(|c| !c.is_control()).take(most).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROXY: &str = "172.30.2.20";

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        pairs.iter().map(|(k, v)| (http::HeaderName::from_static(k), v.parse().unwrap())).collect()
    }

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn only_our_proxy_may_say_who_is_calling() {
        let said = headers(&[
            ("x-real-ip", "203.0.113.7"),
            ("cf-ipcountry", "ID"),
            ("user-agent", "curl/8"),
            ("cf-ray", "8f2"),
        ]);
        let network = Network::from_proxy(&said, ip(PROXY), ip(PROXY)).unwrap();
        assert_eq!((network.ip, network.country), (ip("203.0.113.7"), Country::parse("ID")));
        assert_eq!((network.user_agent.as_str(), network.ray.as_str()), ("curl/8", "8f2"));
        assert_eq!(Network::from_proxy(&said, ip("172.30.2.21"), ip(PROXY)), Err(NotOurProxy));
        assert_eq!(Network::from_proxy(&headers(&[]), ip(PROXY), ip(PROXY)), Err(NotOurProxy));
        // The same proxy seen through an IPv6 socket.
        assert!(Network::from_proxy(&said, ip("::ffff:172.30.2.20"), ip(PROXY)).is_ok());
    }

    #[test]
    fn forwarded_headers_from_the_customer_are_not_read() {
        let said =
            headers(&[("x-real-ip", "203.0.113.7"), ("x-forwarded-for", "1.1.1.1"), ("forwarded", "for=1.1.1.1")]);
        assert_eq!(Network::from_proxy(&said, ip(PROXY), ip(PROXY)).unwrap().ip, ip("203.0.113.7"));
    }

    #[test]
    fn unknown_countries_are_no_country() {
        for text in ["XX", "T1", "", "id", "IDN", "I"] {
            assert_eq!(Country::parse(text), None, "{text}");
        }
        assert_eq!(Country::parse("SG").unwrap().as_str(), "SG");
    }

    #[test]
    fn one_household_is_one_network() {
        assert_eq!(net_of(ip("2001:db8:1:2:aaaa::1")), net_of(ip("2001:db8:1:2:bbbb::9")));
        assert_ne!(net_of(ip("2001:db8:1:2::1")), net_of(ip("2001:db8:1:3::1")));
        assert_eq!(net_of(ip("203.0.113.7")), "203.0.113.7");
        assert_eq!(net_of(ip("::ffff:203.0.113.7")), "203.0.113.7");
    }

    #[test]
    fn a_long_or_strange_user_agent_is_cut() {
        let long = format!("a\tb{}", "x".repeat(500));
        let said = headers(&[("x-real-ip", "203.0.113.7"), ("user-agent", &long)]);
        let agent = Network::from_proxy(&said, ip(PROXY), ip(PROXY)).unwrap().user_agent;
        assert_eq!(agent.chars().count(), 200);
        assert!(agent.starts_with("abx"));
    }
}
