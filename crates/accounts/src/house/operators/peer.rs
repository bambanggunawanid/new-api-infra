use std::net::IpAddr;

use blance_common::NotOurProxy;
use http::HeaderMap;

use crate::house::text::one_line;

/// Who knocks at the operators' door, as the proxy inside the private network reports it (accounts.md 7.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpsPeer {
    /// The address inside the private network.
    pub ip: String,
    /// The network's own login of the person. `None`: the device has a tag instead.
    pub login: Option<String>,
    pub user_agent: String,
}

impl OpsPeer {
    /// Reads what the proxy at `trusted` says. Any process of the machine can write these headers, so whoever does not come
    /// from the proxy gets 403, and the login is an extra lock and never the key.
    pub fn from_proxy(headers: &HeaderMap, peer: IpAddr, trusted: IpAddr) -> Result<Self, NotOurProxy> {
        if peer.to_canonical() != trusted.to_canonical() {
            return Err(NotOurProxy);
        }
        let text = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).unwrap_or_default().trim();
        // The last one was added by the proxy itself.
        let ip = text("x-forwarded-for").rsplit(',').next().unwrap_or_default().trim();
        let ip: IpAddr = ip.parse().map_err(|_| NotOurProxy)?;
        let login = one_line(text("tailscale-user-login"), 200).to_lowercase();
        Ok(Self {
            ip: ip.to_canonical().to_string(),
            login: (!login.is_empty()).then_some(login),
            user_agent: one_line(text("user-agent"), 200),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_proxy_of_the_private_network_may_say_who_comes() {
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", "10.0.0.1, 100.64.0.9".parse().unwrap());
        headers.insert("tailscale-user-login", "Ayu@example.com".parse().unwrap());
        let (proxy, other) = ("172.30.3.2".parse().unwrap(), "172.30.3.9".parse().unwrap());
        let peer = OpsPeer::from_proxy(&headers, proxy, proxy).unwrap();
        assert_eq!((peer.ip.as_str(), peer.login.as_deref()), ("100.64.0.9", Some("ayu@example.com")));
        assert_eq!(OpsPeer::from_proxy(&headers, other, proxy), Err(NotOurProxy));
        headers.remove("tailscale-user-login");
        assert_eq!(OpsPeer::from_proxy(&headers, proxy, proxy).unwrap().login, None);
        headers.remove("x-forwarded-for");
        assert_eq!(OpsPeer::from_proxy(&headers, proxy, proxy), Err(NotOurProxy));
    }
}
