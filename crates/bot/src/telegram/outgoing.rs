//! The connection to Telegram. It follows no redirect, uses the root certificates inside the program, and never reaches into
//! our own network, whatever the name resolves to (35-security.md 1).

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::redirect::Policy;

/// Keeps only addresses of the open internet. Telegram has no others.
struct PublicOnly;

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let found = tokio::net::lookup_host((name.as_str(), 0)).await?;
            let found: Vec<SocketAddr> = found.filter(|address| is_public(address.ip())).collect();
            if found.is_empty() {
                return Err("the name leads into a private network".into());
            }
            Ok(Box::new(found.into_iter()) as Addrs)
        })
    }
}

fn is_public(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            let shared = a == 100 && (64..128).contains(&b);
            !(ip.is_loopback() || ip.is_private() || ip.is_link_local() || shared || a == 0 || a >= 224)
        }
        // Everything given out to the internet begins with 2 or 3.
        IpAddr::V6(ip) => ip.segments()[0] & 0xe000 == 0x2000,
    }
}

/// A client for `address`. A stand-in in a test has plain http and stands on this machine; nothing else may.
pub(super) fn client(address: &str) -> Option<reqwest::Client> {
    let is_stand_in = address.starts_with("http://");
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    let tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map(|tls| tls.with_root_certificates(roots).with_no_client_auth());
    let client = tls.map_err(|error| error.to_string()).and_then(|tls| {
        reqwest::Client::builder()
            .tls_backend_preconfigured(tls)
            .dns_resolver(Arc::new(PublicOnly))
            .redirect(Policy::none())
            // What may be sent twice is decided by the caller.
            .retry(reqwest::retry::never())
            .no_proxy()
            .referer(false)
            .https_only(!is_stand_in)
            .connect_timeout(Duration::from_secs(10))
            .pool_idle_timeout(Duration::from_secs(60))
            .pool_max_idle_per_host(8)
            .build()
            .map_err(|error| error.without_url().to_string())
    });
    client.inspect_err(|error| tracing::error!(error, "no connection to Telegram can be prepared")).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn security_1_only_addresses_of_the_open_internet_are_called() {
        for inside in [
            "127.0.0.1",
            "10.0.0.1",
            "172.30.7.11",
            "100.64.0.1",
            "169.254.169.254",
            "::1",
            "fd00::1",
            "::ffff:10.0.0.1",
        ] {
            assert!(!is_public(inside.parse().unwrap()), "{inside}");
        }
        for outside in ["149.154.167.220", "2001:67c:4e8:f004::9"] {
            assert!(is_public(outside.parse().unwrap()), "{outside}");
        }
    }
}
