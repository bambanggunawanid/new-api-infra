//! Calls to a provider: IPv4 only, no redirects, no proxy, bounded in time and size, and always clear about whether the
//! request may have arrived.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::redirect::Policy;
use reqwest::{Client, Method, RequestBuilder};
use serde_json::Value;
use url::Url;

use super::AdapterError;

pub(super) const CREATE: Duration = Duration::from_secs(30);
pub(super) const READ: Duration = Duration::from_secs(15);
/// The largest answer we read.
const MOST: usize = 2 << 20;

/// The connections to one provider.
pub(super) struct Web {
    provider: &'static str,
    base: String,
    client: Client,
}

/// An answer in JSON, whatever its status.
pub(super) struct Reply {
    pub status: u16,
    pub body: Value,
}

impl Web {
    /// `base` is the provider's own address; `test` replaces it by a stand-in, which may live on this machine.
    pub fn new(provider: &'static str, base: &str, test: Option<&Url>) -> Result<Self, AdapterError> {
        let failed =
            |error: &dyn std::fmt::Display| AdapterError::unsent(format!("no connections are possible: {error}"));
        // The roots are inside the program: the container has none of its own.
        let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
        let tls = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|error| failed(&error))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let mut client = Client::builder()
            .tls_backend_preconfigured(tls)
            .user_agent("payment-service/1")
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .referer(false)
            .no_proxy()
            .connect_timeout(Duration::from_secs(10))
            .pool_idle_timeout(Duration::from_secs(60))
            .pool_max_idle_per_host(4);
        if test.is_none() {
            client = client.https_only(true).dns_resolver(Arc::new(PublicIpv4));
        }
        let client = client.build().map_err(|error| failed(&error))?;
        let base = test.map_or(base, Url::as_str).trim_end_matches('/').to_owned();
        Ok(Self { provider, base, client })
    }

    pub fn ask(&self, method: Method, path: &str) -> RequestBuilder {
        self.client.request(method, format!("{}{path}", self.base)).header("accept", "application/json")
    }

    /// A question with parameters behind the `?`.
    pub fn look(&self, path: &str, query: &[(&str, &str)]) -> RequestBuilder {
        let query = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(query).finish();
        self.ask(Method::GET, &format!("{path}?{query}"))
    }

    /// Sends it and reads the answer to the end.
    pub async fn send(&self, request: RequestBuilder, time: Duration) -> Result<Reply, AdapterError> {
        let failed = |error: &reqwest::Error, status| {
            // The address may contain a number of the customer's payment; the cause is what matters.
            let text = if error.is_timeout() { "it took too long".to_owned() } else { cause(error) };
            let sent = !(error.is_connect() || error.is_builder());
            let said = if sent { "gave no usable answer" } else { "was not reached" };
            AdapterError::new(format!("{} {said}: {text}", self.provider), sent, status)
        };
        let mut answer = request.timeout(time).send().await.map_err(|error| failed(&error, None))?;
        let status = answer.status().as_u16();
        if answer.status().is_redirection() {
            let text = format!("{} answered HTTP {status} with another address, which is not followed", self.provider);
            return Err(AdapterError::new(text, true, Some(status)));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = answer.chunk().await.map_err(|error| failed(&error, None))? {
            if bytes.len() + chunk.len() > MOST {
                let text = format!("{} answered with more than 2 MB", self.provider);
                return Err(AdapterError::new(text, true, Some(status)));
            }
            bytes.extend_from_slice(&chunk);
        }
        // A page instead of JSON comes from something in between, whatever its status says.
        let body = serde_json::from_slice(&bytes).map_err(|_| {
            let text = format!("{} answered HTTP {status} without JSON", self.provider);
            AdapterError::new(text, true, Some(status).filter(|s| *s >= 400))
        })?;
        Ok(Reply { status, body })
    }
}

/// The innermost reason, without the address.
fn cause(error: &reqwest::Error) -> String {
    let mut inner: &dyn std::error::Error = error;
    while let Some(next) = inner.source() {
        inner = next;
    }
    inner.to_string()
}

/// Looks names up and keeps only public IPv4 addresses. Tripay lets in only the one IPv4 address it was told, and a name
/// that points into our own network is an attack (35-security.md 1).
struct PublicIpv4;

impl Resolve for PublicIpv4 {
    fn resolve(&self, name: Name) -> Resolving {
        let name = name.as_str().to_owned();
        Box::pin(async move {
            let found = tokio::net::lookup_host((name.as_str(), 0)).await?;
            let good: Vec<SocketAddr> = found.filter(|addr| is_public_v4(addr.ip())).collect();
            if good.is_empty() {
                return Err(format!("{name} has no public IPv4 address").into());
            }
            Ok(Box::new(good.into_iter()) as Addrs)
        })
    }
}

fn is_public_v4(ip: IpAddr) -> bool {
    let IpAddr::V4(ip) = ip else { return false };
    let [a, b, ..] = ip.octets();
    let is_special = ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_documentation()
        || a == 0
        || a >= 240
        || (a == 100 && (64..128).contains(&b))
        || (a == 198 && (18..20).contains(&b))
        || ip == Ipv4Addr::new(192, 0, 0, 0);
    !is_special
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn security_1_only_public_ipv4_addresses_are_called() {
        let is_good = |text: &str| is_public_v4(text.parse().unwrap());
        for good in ["104.18.2.1", "8.8.8.8", "100.63.0.1", "172.32.0.1"] {
            assert!(is_good(good), "{good}");
        }
        for bad in [
            "127.0.0.1",
            "10.0.0.1",
            "172.30.0.10",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "100.127.255.255",
            "0.0.0.0",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::ffff:8.8.8.8",
            "2606:4700::1",
            "fc00::1",
            "198.18.0.1",
        ] {
            assert!(!is_good(bad), "{bad}");
        }
    }

    #[tokio::test]
    async fn security_1_a_name_that_points_to_this_machine_is_not_called() {
        let web = Web::new("Tripay", "https://localhost:1/api", None).unwrap();
        let Err(error) = web.send(web.ask(Method::GET, "/x"), READ).await else { panic!("nobody may answer") };
        assert!(!error.sent && error.is_outage(), "{error:?}");
        assert!(error.text.contains("no public IPv4 address"), "{error}");
        let plain = Web::new("Tripay", "http://localhost:1/api", None).unwrap();
        let Err(error) = plain.send(plain.ask(Method::GET, "/x"), READ).await else { panic!("nobody may answer") };
        assert!(!error.sent, "{error:?}");
    }
}
