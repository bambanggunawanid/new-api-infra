use std::sync::{Arc, LazyLock};

use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, DnType, IsCa, KeyPair};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use rustls::{ClientConfig, RootCertStore, ServerConfig};
use tokio_rustls::TlsAcceptor;

/// How a stand-in talks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Tls {
    /// Plain HTTP/1.1, and HTTP/2 for clients that start with it.
    #[default]
    Off,
    /// TLS with HTTP/2 and HTTP/1.1.
    Http2,
    /// TLS that offers only HTTP/1.1.
    Http1,
}

/// The certificate authority of this test process. A client that trusts it accepts every stand-in; all others refuse.
pub struct TestCa {
    issuer: CertifiedIssuer<'static, KeyPair>,
}

static SHARED: LazyLock<TestCa> = LazyLock::new(|| {
    let mut params = CertificateParams::new(Vec::new()).expect("no names are valid names");
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.distinguished_name.push(DnType::CommonName, "test authority, valid nowhere");
    let key = KeyPair::generate().expect("a key can be made");
    TestCa { issuer: CertifiedIssuer::self_signed(params, key).expect("a certificate can be made") }
});

impl TestCa {
    /// The one authority that signs for all stand-ins of this process.
    pub fn shared() -> &'static Self {
        &SHARED
    }

    /// The certificate as text, for a program that reads it from a file.
    pub fn pem(&self) -> String {
        self.issuer.pem()
    }

    /// The certificate as bytes.
    pub fn der(&self) -> &CertificateDer<'static> {
        self.issuer.der()
    }

    /// Root certificates that hold only this authority.
    pub fn roots(&self) -> RootCertStore {
        let mut roots = RootCertStore::empty();
        roots.add(self.der().clone()).expect("the certificate is valid");
        roots
    }

    /// Settings for a client that trusts only this authority.
    pub fn client_config(&self) -> ClientConfig {
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .expect("the provider knows the default versions")
            .with_root_certificates(self.roots())
            .with_no_client_auth()
    }

    /// Accepts TLS connections for `localhost` and 127.0.0.1.
    pub(crate) fn acceptor(&self, protocols: &[&str]) -> TlsAcceptor {
        let names = vec!["localhost".to_owned(), "127.0.0.1".to_owned()];
        let key = KeyPair::generate().expect("a key can be made");
        let certificate = CertificateParams::new(names)
            .and_then(|params| params.signed_by(&key, &self.issuer))
            .expect("a certificate can be made");
        let mut config = ServerConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .expect("the provider knows the default versions")
            .with_no_client_auth()
            .with_single_cert(vec![certificate.der().clone()], PrivatePkcs8KeyDer::from(key.serialize_der()).into())
            .expect("the key fits the certificate");
        config.alpn_protocols = protocols.iter().map(|name| name.as_bytes().to_vec()).collect();
        TlsAcceptor::from(Arc::new(config))
    }
}

impl std::fmt::Debug for TestCa {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TestCa")
    }
}
