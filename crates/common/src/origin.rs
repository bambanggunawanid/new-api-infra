use std::fmt;

use url::{Host, Url};

/// The address of one of our doors: scheme, host and port, without a path. `https://example.com`
#[derive(Clone, PartialEq, Eq)]
pub struct Origin(Url);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum OriginError {
    #[error("write a full address such as https://example.com")]
    NotAnAddress,
    #[error("write only the address, without a path, query or user")]
    MoreThanAnAddress,
    #[error("use https")]
    NotHttps,
}

impl Origin {
    /// Plain http is accepted only for this machine, which is what tests use.
    pub fn parse(text: &str) -> Result<Self, OriginError> {
        let url = Url::parse(text.trim()).map_err(|_| OriginError::NotAnAddress)?;
        if !matches!(url.scheme(), "https" | "http") || url.host().is_none() {
            return Err(OriginError::NotAnAddress);
        }
        if url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(OriginError::MoreThanAnAddress);
        }
        let origin = Self(url);
        if origin.0.scheme() == "http" && !origin.is_this_machine() {
            return Err(OriginError::NotHttps);
        }
        Ok(origin)
    }

    pub fn is_this_machine(&self) -> bool {
        match self.0.host() {
            Some(Host::Domain(name)) => name == "localhost" || name.ends_with(".localhost"),
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            None => false,
        }
    }

    pub fn is_https(&self) -> bool {
        self.0.scheme() == "https"
    }

    /// Host, and port when it is not the usual one: what a browser sends as `Host`.
    pub fn authority(&self) -> String {
        let host = self.host();
        self.0.port().map_or_else(|| host.to_owned(), |port| format!("{host}:{port}"))
    }

    pub fn host(&self) -> &str {
        self.0.host_str().unwrap_or_default()
    }

    /// The full address of a path on this door. `path` begins with `/`.
    pub fn at(&self, path: &str) -> String {
        format!("{self}{path}")
    }

    /// Whether `other` is this host or a name below it. `www.` in front of this host does not count.
    pub fn covers(&self, other: &Self) -> bool {
        let mine = self.host().strip_prefix("www.").unwrap_or(self.host());
        other.host() == mine || other.host().strip_suffix(mine).is_some_and(|rest| rest.ends_with('.'))
    }
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}://{}", self.0.scheme(), self.authority())
    }
}

impl fmt::Debug for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_without_a_path() {
        let site = Origin::parse(" https://Example.com/ ").unwrap();
        assert_eq!(
            (site.to_string().as_str(), site.at("/app")),
            ("https://example.com", "https://example.com/app".to_owned())
        );
        assert_eq!(Origin::parse("https://example.com:8443").unwrap().authority(), "example.com:8443");
        assert_eq!(Origin::parse("https://example.com:443").unwrap().authority(), "example.com");
        for (text, error) in [
            ("example.com", OriginError::NotAnAddress),
            ("ftp://example.com", OriginError::NotAnAddress),
            ("https://example.com/app", OriginError::MoreThanAnAddress),
            ("https://me@example.com", OriginError::MoreThanAnAddress),
            ("https://example.com?x=1", OriginError::MoreThanAnAddress),
            ("http://example.com", OriginError::NotHttps),
        ] {
            assert_eq!(Origin::parse(text), Err(error), "{text}");
        }
    }

    #[test]
    fn plain_http_is_for_this_machine_only() {
        for text in ["http://localhost:8080", "http://127.0.0.1:1", "http://[::1]:9", "http://app.localhost"] {
            assert!(Origin::parse(text).unwrap().is_this_machine(), "{text}");
        }
        assert_eq!(Origin::parse("http://127.0.0.1.example.com"), Err(OriginError::NotHttps));
    }

    #[test]
    fn a_site_covers_its_own_names_and_no_lookalikes() {
        let site = Origin::parse("https://www.example.com").unwrap();
        for (text, covered) in [
            ("https://api.example.com", true),
            ("https://example.com", true),
            ("https://notexample.com", false),
            ("https://example.com.evil.test", false),
        ] {
            assert_eq!(site.covers(&Origin::parse(text).unwrap()), covered, "{text}");
        }
    }
}
