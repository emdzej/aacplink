//! TLS inside the AA framing. The head unit is the TLS *client* and must present a
//! certificate the phone trusts (issued under Google's Android Auto CA); the phone's
//! certificate is not checked, as on real head units.

use std::{
    io::{self, Read, Write},
    path::Path,
    sync::Arc,
};

use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{CryptoProvider, ring},
    pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime, pem::PemObject},
};

use crate::{Error, Result};

/// The head unit's certificate chain and private key.
#[derive(Debug)]
pub struct Identity {
    pub chain: Vec<CertificateDer<'static>>,
    pub key: PrivateKeyDer<'static>,
}

impl Clone for Identity {
    fn clone(&self) -> Self {
        Self {
            chain: self.chain.clone(),
            key: self.key.clone_key(),
        }
    }
}

impl Identity {
    /// Load PEM files: `cert` may hold the whole chain.
    pub fn from_pem_files(cert: &Path, key: &Path) -> Result<Self> {
        let chain = CertificateDer::pem_file_iter(cert)
            .and_then(|it| it.collect::<std::result::Result<Vec<_>, _>>())
            .map_err(|e| Error::Certificate(format!("{}: {e}", cert.display())))?;
        if chain.is_empty() {
            return Err(Error::Certificate(format!(
                "{}: no certificate",
                cert.display()
            )));
        }
        let key = PrivateKeyDer::from_pem_file(key)
            .map_err(|e| Error::Certificate(format!("{}: {e}", key.display())))?;
        Ok(Self { chain, key })
    }
}

#[derive(Debug)]
struct AcceptAnyPhone(Arc<CryptoProvider>);

impl ServerCertVerifier for AcceptAnyPhone {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

pub struct Tls {
    conn: ClientConnection,
}

impl Tls {
    pub fn new(id: &Identity) -> Result<Self> {
        // ring builds everywhere without CMake; its missing post-quantum key exchange
        // does not matter for TLS 1.2, which is all phones speak here.
        #[allow(deprecated)]
        let provider = Arc::new(ring::default_provider());
        let mut config = ClientConfig::builder_with_provider(provider.clone())
            // Head units speak TLS 1.2 (aasdk pins it); phones expect that.
            .with_protocol_versions(&[&rustls::version::TLS12])
            .map_err(Error::Tls)?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAnyPhone(provider)))
            .with_client_auth_cert(id.chain.clone(), id.key.clone_key())
            .map_err(Error::Tls)?;
        config.enable_sni = false;
        let name = ServerName::try_from("android-auto").expect("valid name");
        let conn = ClientConnection::new(Arc::new(config), name).map_err(Error::Tls)?;
        Ok(Self { conn })
    }

    pub fn is_handshaking(&self) -> bool {
        self.conn.is_handshaking()
    }

    /// Pending TLS bytes to send (handshake records or encrypted data).
    pub fn take_outgoing(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        while self.conn.wants_write() {
            if self.conn.write_tls(&mut out).is_err() {
                break;
            }
        }
        out
    }

    /// Feed TLS bytes from the phone; returns any application plaintext.
    pub fn feed(&mut self, mut data: &[u8]) -> Result<Vec<u8>> {
        while !data.is_empty() {
            self.conn.read_tls(&mut data).map_err(Error::Io)?;
            self.conn.process_new_packets().map_err(Error::Tls)?;
        }
        let mut plain = Vec::new();
        match self.conn.reader().read_to_end(&mut plain) {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(Error::Io(e)),
        }
        Ok(plain)
    }

    pub fn encrypt(&mut self, plain: &[u8]) -> Vec<u8> {
        // Writing into rustls' own buffer cannot fail after the handshake.
        let _ = self.conn.writer().write_all(plain);
        self.take_outgoing()
    }
}
