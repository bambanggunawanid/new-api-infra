//! Connections to services outside. They follow no redirect, use the root certificates inside the program, and never reach
//! into our own network, whatever a name resolves to (35-security.md 1).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::redirect::Policy;

/// Whether an address belongs to the open internet.
pub fn is_public(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => is_public_v6(ip),
    }
}

const fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    let shared = a == 100 && b >= 64 && b < 128;
    let special = a == 0 || a >= 224 || (a == 192 && b == 0 && c == 0) || (a == 198 && (b == 18 || b == 19));
    !(ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_documentation() || shared || special)
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    let parts = ip.segments();
    // Two ways to write an IPv4 address inside an IPv6 address: translated (64:ff9b::/96) and 6to4 (2002::/16).
    let inside = |high: u16, low: u16| {
        let ([a, b], [c, d]) = (high.to_be_bytes(), low.to_be_bytes());
        is_public_v4(Ipv4Addr::new(a, b, c, d))
    };
    match parts {
        [0x64, 0xff9b, 0, 0, 0, 0, high, low] | [0x2002, high, low, ..] => inside(high, low),
        // Everything given out to the internet begins with 2 or 3; 2001:db8::/32 is for examples.
        [first, second, ..] => first & 0xe000 == 0x2000 && !(first == 0x2001 && second == 0xdb8),
    }
}

/// Looks up a name and keeps only addresses on the open internet. `may_be_local` is for test builds.
pub async fn look_up(host: &str, port: u16, may_be_local: bool) -> Result<Vec<SocketAddr>, String> {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let found = tokio::net::lookup_host((host, port)).await.map_err(|_| "the name was not found".to_owned())?;
    let found: Vec<_> = found.filter(|address| may_be_local || is_public(address.ip())).collect();
    if found.is_empty() { Err("the name leads into a private network".to_owned()) } else { Ok(found) }
}

/// Used by the HTTP client whenever it connects, so a name cannot change its address after a check.
struct PublicOnly {
    may_be_local: bool,
}

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        let may_be_local = self.may_be_local;
        Box::pin(async move {
            let found = look_up(name.as_str(), 0, may_be_local).await?;
            Ok(Box::new(found.into_iter()) as Addrs)
        })
    }
}

/// A client for one outside service. `None` when it cannot be made, which only a broken build does: the caller then acts as
/// if the service did not answer.
pub fn client(timeout: Duration, may_be_local: bool) -> Option<reqwest::Client> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    let tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map(|tls| tls.with_root_certificates(roots).with_no_client_auth());
    let client = tls.map_err(|error| error.to_string()).and_then(|tls| {
        reqwest::Client::builder()
            .tls_backend_preconfigured(tls)
            .dns_resolver(Arc::new(PublicOnly { may_be_local }))
            .redirect(Policy::none())
            .no_proxy()
            .https_only(!may_be_local)
            .connect_timeout(timeout)
            .timeout(timeout)
            .pool_max_idle_per_host(2)
            .build()
            .map_err(|error| error.to_string())
    });
    client.inspect_err(|error| tracing::error!(error, "no client for outside services")).ok()
}

/// Reads an answer of at most `most` bytes. `None`: more, or the connection broke.
pub async fn read_all(mut answer: reqwest::Response, most: usize) -> Option<Vec<u8>> {
    let mut all = Vec::new();
    while let Some(part) = answer.chunk().await.ok()? {
        if all.len() + part.len() > most {
            return None;
        }
        all.extend_from_slice(&part);
    }
    Some(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_addresses_of_the_open_internet_are_public() {
        for inside in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.9",
            "0.0.0.0",
            "255.255.255.255",
            "224.0.0.1",
            "192.0.0.8",
            "198.18.0.1",
            "203.0.113.7",
            "::1",
            "::",
            "fe80::1",
            "fc00::1",
            "fd12::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "64:ff9b::7f00:1",
            "2002:7f00:1::1",
            "2001:db8::1",
        ] {
            assert!(!is_public(inside.parse().unwrap()), "{inside}");
        }
        for outside in
            ["1.1.1.1", "8.8.8.8", "100.63.0.1", "100.128.0.1", "172.32.0.1", "2606:4700::1111", "64:ff9b::808:808"]
        {
            assert!(is_public(outside.parse().unwrap()), "{outside}");
        }
    }

    #[tokio::test]
    async fn a_name_that_leads_to_this_machine_is_refused() {
        assert!(look_up("127.0.0.1", 25, false).await.is_err());
        assert!(look_up("[::1]", 25, false).await.is_err());
        assert!(look_up("localhost", 25, false).await.is_err());
        assert!(look_up("localhost", 25, true).await.is_ok());
        let client = client(Duration::from_secs(2), false).unwrap();
        assert!(client.get("https://localhost:1/").send().await.is_err());
    }
}
