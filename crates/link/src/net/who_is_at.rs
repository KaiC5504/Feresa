//! Which device is at an address.

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, OnceLock};

use noq::crypto::rustls::QuicClientConfig;
use rustls::client::ResolvesClientCert;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime, alg_id};
use rustls::sign::CertifiedKey;
use rustls::{DigitallySignedStruct, SignatureScheme};
use tokio::time::timeout;

use super::{Bind, GREETING, PAIR, out_of_reach};
use crate::PeerId;

/// Asks the device at `address` for its key, which iroh wants to know before it connects. The
/// answer proves nothing: the connection made with it does.
pub(super) async fn who_is_at(address: SocketAddr, bind: Bind) -> io::Result<PeerId> {
    let asker = Arc::new(KeyAsker::default());
    let mut tls = rustls::ClientConfig::builder_with_provider(iroh::tls::default_provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(io::Error::other)?
        .dangerous()
        .with_custom_certificate_verifier(asker.clone())
        .with_client_cert_resolver(asker.clone());
    tls.alpn_protocols = vec![PAIR.to_vec()];
    tls.enable_sni = false;
    let tls = QuicClientConfig::try_from(tls).map_err(io::Error::other)?;

    let from = noq::Endpoint::client((IpAddr::V4(bind.ip()), 0).into())?;
    let config = noq::ClientConfig::new(Arc::new(tls));
    let asking = from
        .connect_with(config, address, "feresa.invalid")
        .map_err(out_of_reach)?;
    let hung_up = timeout(GREETING, asking).await;
    match asker.key.get() {
        Some(id) => Ok(*id),
        None => Err(match hung_up {
            Ok(Err(err)) => out_of_reach(err),
            _ => out_of_reach("nobody answered"),
        }),
    }
}

/// Keeps the key a device shows and hangs up.
#[derive(Debug, Default)]
struct KeyAsker {
    key: OnceLock<PeerId>,
}

/// iroh talks only to a client that says it could show a key too. This one hangs up before that.
impl ResolvesClientCert for KeyAsker {
    fn resolve(&self, _: &[&[u8]], _: &[SignatureScheme]) -> Option<Arc<CertifiedKey>> {
        None
    }

    fn only_raw_public_keys(&self) -> bool {
        true
    }

    fn has_certs(&self) -> bool {
        false
    }
}

impl ServerCertVerifier for KeyAsker {
    fn verify_server_cert(
        &self,
        shown: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if let Some(&key) = shown.last_chunk()
            && *rustls::sign::public_key_to_spki(&alg_id::ED25519, key) == **shown
        {
            let _ = self.key.set(PeerId(key));
        }
        Err(rustls::Error::General("only asking for the key".into()))
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::HandshakeNotComplete)
    }

    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::HandshakeNotComplete)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }

    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}
