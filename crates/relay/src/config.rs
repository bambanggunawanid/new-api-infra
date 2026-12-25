//! Settings from the environment. What operators change while the server runs stands in the table `settings`, and
//! everything about a provider in the table `providers`; so there is nearly nothing left here.

use blance_common::{Env, Problem};
use rustls::RootCertStore;

use crate::provider::public_roots;
use crate::time::{Skew, Timer};

/// Settings of the model API.
#[derive(Clone)]
pub struct Config {
    /// Certificates that a provider may show.
    pub(crate) roots: RootCertStore,
    /// Providers may be on this machine and speak plain http. Only a test build can ask for it.
    pub(crate) trust_this_machine: bool,
    pub(crate) skew: Option<Skew>,
}

impl Default for Config {
    fn default() -> Self {
        Self { roots: public_roots(), trust_this_machine: false, skew: None }
    }
}

impl Config {
    /// Reads the settings. A test build (feature `testing`) also knows `TEST_LOOPBACK_PROVIDERS=1`, and `TEST_PROVIDER_CA`:
    /// a file with the certificate that providers on this machine show instead of one of the public web.
    pub fn from_env(env: &Env) -> Result<Self, Vec<Problem>> {
        let read = env.reader();
        #[cfg(feature = "testing")]
        let (mut read, mut config) = (read, Self::default());
        #[cfg(feature = "testing")]
        {
            config.trust_this_machine = read.or("TEST_LOOPBACK_PROVIDERS", false);
            if let Some(file) = read.maybe::<std::path::PathBuf>("TEST_PROVIDER_CA") {
                match only(&file) {
                    Some(roots) => config.roots = roots,
                    None => read.problem("TEST_PROVIDER_CA", "name a file with a certificate in PEM"),
                }
            }
        }
        #[cfg(not(feature = "testing"))]
        let config = Self::default();
        read.build(|| Some(config))
    }

    pub(crate) fn timer(&self) -> Timer {
        Timer::new(self.skew.clone())
    }
}

/// The one certificate of this file.
#[cfg(feature = "testing")]
fn only(file: &std::path::Path) -> Option<RootCertStore> {
    use rustls::pki_types::{CertificateDer, pem::PemObject as _};
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from_pem_file(file).ok()?).ok()?;
    Some(roots)
}

#[cfg(feature = "testing")]
impl Config {
    /// Providers are stand-ins on this machine.
    #[must_use]
    pub fn trusting_this_machine(mut self) -> Self {
        self.trust_this_machine = true;
        self
    }

    /// Accepts these certificates instead of those of the public web.
    #[must_use]
    pub fn with_roots(mut self, roots: RootCertStore) -> Self {
        self.roots = roots;
        self
    }

    /// Waiting times pass as fast as the test says: the function tells how far time was moved since the start.
    #[must_use]
    pub fn with_skew(mut self, skew: impl Fn() -> std::time::Duration + Send + Sync + 'static) -> Self {
        self.skew = Some(std::sync::Arc::new(skew));
        self
    }
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let roots = self.roots.roots.len();
        write!(f, "Config({roots} roots, trust_this_machine: {})", self.trust_this_machine)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn security_1_only_a_test_build_that_is_told_so_trusts_this_machine() {
        let read = |pairs: &[(&str, &str)]| Config::from_env(&Env::from_pairs(pairs.iter().copied()));
        let usual = read(&[]).unwrap();
        assert!(!usual.trust_this_machine && usual.skew.is_none());
        assert!(usual.roots.roots.len() > 50, "the authorities of the public web");
        assert!(read(&[("TEST_LOOPBACK_PROVIDERS", "1")]).unwrap().trust_this_machine);
        assert_eq!(read(&[("TEST_LOOPBACK_PROVIDERS", "perhaps")]).unwrap_err().len(), 1);
        assert!(format!("{usual:?}").contains("trust_this_machine: false"));
        assert_eq!(read(&[("TEST_PROVIDER_CA", "/nowhere.pem")]).unwrap_err().len(), 1);
    }
}
