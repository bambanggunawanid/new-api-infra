//! Plays Cloudflare and the tunnel: HTTPS for both names, passed on to the right door of nginx.

use std::sync::Arc;

use rustls::ServerConfig;
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;

use crate::{Failure, serve};

/// Runs until it is told to stop.
pub async fn run() -> Result<(), Failure> {
    let chain = CertificateDer::pem_file_iter("/tls/cert.pem")?.collect::<Result<Vec<_>, _>>()?;
    let key = PrivateKeyDer::from_pem_file("/tls/key.pem")?;
    let config = ServerConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(chain, key)?;
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("0.0.0.0:443").await?;
    println!("the tunnel is open");
    let customers = async {
        loop {
            let Ok((socket, _)) = listener.accept().await else { continue };
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(mut outside) = acceptor.accept(socket).await else { return };
                let api = outside.get_ref().1.server_name().is_some_and(|name| name.starts_with("api."));
                if let Ok(mut inside) = TcpStream::connect(("edge-proxy", if api { 80 } else { 8080 })).await {
                    let _ = tokio::io::copy_bidirectional(&mut outside, &mut inside).await;
                }
            });
        }
    };
    tokio::select! {
        () = customers => Ok(()),
        told = serve::until_told() => told,
    }
}

pub async fn ready() -> Result<(), Failure> {
    TcpStream::connect("127.0.0.1:443").await?;
    Ok(())
}

/// Passes every connection on, so that a browser outside of the machine reaches the public end of the tunnel.
pub async fn pass(at: &str, to: &str) -> Result<(), Failure> {
    let listener = TcpListener::bind(at).await?;
    loop {
        let Ok((mut outside, _)) = listener.accept().await else { continue };
        let to = to.to_owned();
        tokio::spawn(async move {
            if let Ok(mut inside) = TcpStream::connect(to).await {
                let _ = tokio::io::copy_bidirectional(&mut outside, &mut inside).await;
            }
        });
    }
}
