//! Opens one connection to a provider: name, address check, TCP, TLS.

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use blance_common::Stop;
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, RootCertStore};
use socket2::{SockRef, TcpKeepalive};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

use super::address::{Target, is_public};
use super::health::Health;
use crate::time::Timer;

/// The most time for finding the name and connecting, again for TLS, and again for the first word over HTTP/2.
pub(super) const CONNECT: Duration = Duration::from_secs(5);
/// A connection whose peer is silently gone is found after this time.
const LOST_AFTER: Duration = Duration::from_secs(20);

/// Why no connection could be opened. Nothing of a request has left this server.
#[derive(Clone, Debug, thiserror::Error)]
pub(crate) enum DialError {
    #[error("the name of the provider was not found")]
    Name,
    #[error("the provider's name leads into a private network")]
    Private,
    #[error("the connection was not accepted: {0}")]
    Tcp(Arc<io::Error>),
    #[error("the secure connection failed: {0}")]
    Tls(Arc<io::Error>),
    #[error("the provider did not answer within 5 seconds")]
    TooSlow,
    #[error("{0}")]
    Http(String),
}

/// The way to one provider, for both kinds of connections.
#[derive(Clone)]
pub(super) struct Road {
    pub dialer: Dialer,
    pub target: Arc<Target>,
    pub health: Arc<Health>,
    pub timer: Timer,
    pub stop: Stop,
    /// Connections that were ever opened, or tried.
    pub dials: Arc<AtomicU64>,
}

impl Road {
    /// Opens a connection. The flag says whether the provider chose HTTP/2.
    pub async fn dial(&self) -> Result<(Socket, bool), DialError> {
        self.dials.fetch_add(1, Ordering::Relaxed);
        self.dialer.dial(&self.target).await
    }
}

/// Opens connections with the certificates that this program trusts.
#[derive(Clone)]
pub(crate) struct Dialer {
    tls: TlsConnector,
    trust_this_machine: bool,
}

impl Dialer {
    pub fn new(roots: RootCertStore, trust_this_machine: bool) -> Result<Self, rustls::Error> {
        // The provider is named: a second TLS library somewhere in the program must not change what happens here.
        let library = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let mut config = ClientConfig::builder_with_provider(library)
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth();
        config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        Ok(Self { tls: TlsConnector::from(Arc::new(config)), trust_this_machine })
    }

    async fn dial(&self, target: &Target) -> Result<(Socket, bool), DialError> {
        let tcp = timeout(CONNECT, self.connect(target)).await.map_err(|_| DialError::TooSlow)??;
        if !target.is_https {
            return Ok((Socket::Plain(tcp), false));
        }
        let name = ServerName::try_from(target.host.clone()).map_err(|_| DialError::Name)?;
        let tls = timeout(CONNECT, self.tls.connect(name, tcp)).await.map_err(|_| DialError::TooSlow)?;
        let tls = tls.map_err(|error| DialError::Tls(Arc::new(error)))?;
        let is_http2 = tls.get_ref().1.alpn_protocol() == Some(b"h2");
        Ok((Socket::Tls(Box::new(tls)), is_http2))
    }

    async fn connect(&self, target: &Target) -> Result<TcpStream, DialError> {
        let addresses: Vec<SocketAddr> = match target.host.parse::<IpAddr>() {
            Ok(ip) => vec![SocketAddr::new(ip, target.port)],
            Err(_) => tokio::net::lookup_host((target.host.as_str(), target.port))
                .await
                .map_err(|_| DialError::Name)?
                .take(16)
                .collect(),
        };
        // Every address is checked, and the one that was checked is used: asking twice could give two answers.
        let allowed: Vec<SocketAddr> =
            addresses.iter().copied().filter(|a| self.trust_this_machine || is_public(a.ip())).collect();
        if allowed.is_empty() {
            return Err(if addresses.is_empty() { DialError::Name } else { DialError::Private });
        }
        let mut last = DialError::TooSlow;
        let share = CONNECT / u32::try_from(allowed.len().min(3)).unwrap_or(1);
        for address in allowed {
            match timeout(share, TcpStream::connect(address)).await {
                Ok(Ok(tcp)) => {
                    prepare(&tcp).map_err(|error| DialError::Tcp(Arc::new(error)))?;
                    return Ok(tcp);
                }
                Ok(Err(error)) => last = DialError::Tcp(Arc::new(error)),
                Err(_) => last = DialError::TooSlow,
            }
        }
        Err(last)
    }
}

fn prepare(tcp: &TcpStream) -> io::Result<()> {
    tcp.set_nodelay(true)?;
    let socket = SockRef::from(tcp);
    let probes = TcpKeepalive::new().with_time(LOST_AFTER).with_interval(Duration::from_secs(5)).with_retries(3);
    socket.set_tcp_keepalive(&probes)?;
    socket.set_tcp_user_timeout(Some(LOST_AFTER))
}

/// The certificates of the public web, built into the program.
pub(crate) fn public_roots() -> RootCertStore {
    RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() }
}

/// A connection with or without TLS.
pub(crate) enum Socket {
    Plain(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
}

impl AsyncRead for Socket {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(io) => Pin::new(io).poll_read(cx, buf),
            Self::Tls(io) => Pin::new(io.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for Socket {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Plain(io) => Pin::new(io).poll_write(cx, buf),
            Self::Tls(io) => Pin::new(io.as_mut()).poll_write(cx, buf),
        }
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        parts: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Plain(io) => Pin::new(io).poll_write_vectored(cx, parts),
            Self::Tls(io) => Pin::new(io.as_mut()).poll_write_vectored(cx, parts),
        }
    }

    fn is_write_vectored(&self) -> bool {
        match self {
            Self::Plain(io) => io.is_write_vectored(),
            Self::Tls(io) => io.is_write_vectored(),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(io) => Pin::new(io).poll_flush(cx),
            Self::Tls(io) => Pin::new(io.as_mut()).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(io) => Pin::new(io).poll_shutdown(cx),
            Self::Tls(io) => Pin::new(io.as_mut()).poll_shutdown(cx),
        }
    }
}
