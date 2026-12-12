//! TLS 1.3 between two devices whose public keys were confirmed out of band.

use std::{io, net::TcpStream, sync::Arc, time::Duration};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use ring::{rand::SystemRandom, signature::Ed25519KeyPair};
use rustls::{
    client::{
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        AlwaysResolvesClientRawPublicKeys,
    },
    crypto::{ring as provider, verify_tls13_signature_with_raw_key, CryptoProvider},
    pki_types::{
        CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, SubjectPublicKeyInfoDer,
        UnixTime,
    },
    server::{
        danger::{ClientCertVerified, ClientCertVerifier},
        AlwaysResolvesServerRawPublicKeys,
    },
    sign::CertifiedKey,
    CertificateError, ClientConfig, ClientConnection, DigitallySignedStruct, DistinguishedName,
    Error, ServerConfig, ServerConnection, SignatureScheme, StreamOwned,
};
use sha2::{Digest, Sha256};

const ALPN: &[u8] = b"gall-drop-portal";

/// The *ring* provider. rustls 0.23.48 deprecated it for lacking post-quantum key
/// exchange; both ends are Gall with keys pinned out of band, and aws-lc-rs would
/// add a C and assembler toolchain to every platform build.
#[allow(deprecated)]
fn ring_provider() -> CryptoProvider {
    provider::default_provider()
}

const PAIRING_PREFIX: &str = "gall1-";
const PAIRING_PAYLOAD_LENGTH: usize = 43;

/// Full SHA-256 fingerprint of a device's TLS public key. Compare or
/// exchange its display value over a trusted channel before saving it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PairingCode([u8; 32]);

impl std::fmt::Display for PairingCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{PAIRING_PREFIX}{}",
            URL_SAFE_NO_PAD.encode(self.0)
        )
    }
}

impl std::str::FromStr for PairingCode {
    type Err = io::Error;

    fn from_str(text: &str) -> io::Result<Self> {
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid Drop Portal pairing code",
            )
        };
        let payload = text
            .trim()
            .strip_prefix(PAIRING_PREFIX)
            .ok_or_else(invalid)?;
        if payload.len() != PAIRING_PAYLOAD_LENGTH {
            return Err(invalid());
        }
        let bytes = URL_SAFE_NO_PAD.decode(payload).map_err(|_| invalid())?;
        let fingerprint = bytes.try_into().map_err(|_| invalid())?;
        let code = Self(fingerprint);
        if URL_SAFE_NO_PAD.encode(code.0) != payload {
            return Err(invalid());
        }
        Ok(code)
    }
}

impl PairingCode {
    /// Matches an announcement to a sender, recipient and short-lived offer.
    /// This tag is only a discovery filter. TLS authenticates the devices.
    pub fn discovery_tag(self, recipient: Self, offer_id: u64) -> String {
        let mut hash = Sha256::new();
        hash.update(b"gall-drop-portal discovery v1");
        hash.update(self.0);
        hash.update(recipient.0);
        hash.update(offer_id.to_be_bytes());
        URL_SAFE_NO_PAD.encode(hash.finalize())
    }

    fn for_key(key: &[u8]) -> Self {
        Self(Sha256::digest(key).into())
    }
}

#[derive(Clone)]
pub struct Identity {
    key: Arc<CertifiedKey>,
}

impl Identity {
    /// Returns PKCS#8 private key material for the caller's device key store.
    pub fn generate_key() -> io::Result<PrivatePkcs8KeyDer<'static>> {
        let der = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
            .map_err(|_| io::Error::other("Could not generate Drop Portal identity"))?;
        Ok(PrivatePkcs8KeyDer::from(der.as_ref().to_vec()))
    }

    pub fn from_key(key: PrivatePkcs8KeyDer<'_>) -> io::Result<Self> {
        let key =
            provider::sign::any_supported_type(&PrivateKeyDer::from(key)).map_err(tls_error)?;
        let public = key
            .public_key()
            .ok_or_else(|| io::Error::other("Missing Drop Portal public key"))?;
        Ok(Self {
            key: Arc::new(CertifiedKey::new(
                vec![CertificateDer::from(public.as_ref().to_vec())],
                key,
            )),
        })
    }

    /// Reopens the same device identity on restart. The caller provides a
    /// private application directory whose access policy protects the key.
    pub fn open_or_create(directory: &std::path::Path) -> io::Result<Self> {
        use std::{
            fs,
            io::{Read, Write},
        };

        let target = directory.join("drop-portal-identity.pkcs8");
        let load = |file: fs::File| {
            let mut bytes = Vec::new();
            file.take(1025).read_to_end(&mut bytes)?;
            if bytes.len() > 1024 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Drop Portal identity is too large",
                ));
            }
            Self::from_key(PrivatePkcs8KeyDer::from(bytes))
        };
        match fs::File::open(&target) {
            Ok(file) => return load(file),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }

        let key = Self::generate_key()?;
        let mut staging = tempfile::NamedTempFile::new_in(directory)?;
        staging.write_all(key.secret_pkcs8_der())?;
        staging.as_file().sync_all()?;
        match staging.persist_noclobber(&target) {
            Ok(_) => Self::from_key(key),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                load(fs::File::open(target)?)
            }
            Err(error) => Err(error.error),
        }
    }

    pub fn pairing_code(&self) -> PairingCode {
        PairingCode::for_key(self.key.cert[0].as_ref())
    }

    pub fn connect(
        &self,
        mut socket: TcpStream,
        peer: PairingCode,
        timeout: Duration,
    ) -> io::Result<StreamOwned<ClientConnection, TcpStream>> {
        configure(&socket, timeout)?;
        let mut config = ClientConfig::builder_with_provider(Arc::new(ring_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(tls_error)?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(PinnedKey(peer)))
            .with_client_cert_resolver(Arc::new(AlwaysResolvesClientRawPublicKeys::new(
                self.key.clone(),
            )));
        config.alpn_protocols.push(ALPN.to_vec());
        let name = ServerName::try_from("gall.invalid").expect("static TLS server name");
        let mut connection = ClientConnection::new(Arc::new(config), name).map_err(tls_error)?;
        connection.complete_io(&mut socket)?;
        check_alpn(connection.alpn_protocol())?;
        Ok(StreamOwned::new(connection, socket))
    }

    pub fn accept(
        &self,
        mut socket: TcpStream,
        peer: PairingCode,
        timeout: Duration,
    ) -> io::Result<StreamOwned<ServerConnection, TcpStream>> {
        configure(&socket, timeout)?;
        let mut config = ServerConfig::builder_with_provider(Arc::new(ring_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(tls_error)?
            .with_client_cert_verifier(Arc::new(PinnedKey(peer)))
            .with_cert_resolver(Arc::new(AlwaysResolvesServerRawPublicKeys::new(
                self.key.clone(),
            )));
        config.alpn_protocols.push(ALPN.to_vec());
        config.send_tls13_tickets = 0;
        let mut connection = ServerConnection::new(Arc::new(config)).map_err(tls_error)?;
        connection.complete_io(&mut socket)?;
        check_alpn(connection.alpn_protocol())?;
        Ok(StreamOwned::new(connection, socket))
    }
}

fn configure(socket: &TcpStream, timeout: Duration) -> io::Result<()> {
    socket.set_nodelay(true)?;
    socket.set_read_timeout(Some(timeout))?;
    socket.set_write_timeout(Some(timeout))
}

fn check_alpn(selected: Option<&[u8]>) -> io::Result<()> {
    if selected == Some(ALPN) {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Missing Drop Portal TLS protocol",
        ))
    }
}

fn tls_error(error: Error) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

#[derive(Debug)]
struct PinnedKey(PairingCode);

impl PinnedKey {
    fn verify(&self, key: &CertificateDer<'_>, chain: &[CertificateDer<'_>]) -> Result<(), Error> {
        if PairingCode::for_key(key.as_ref()) == self.0 && chain.is_empty() {
            Ok(())
        } else {
            Err(CertificateError::ApplicationVerificationFailure.into())
        }
    }

    fn verify_signature(
        message: &[u8],
        key: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature_with_raw_key(
            message,
            &SubjectPublicKeyInfoDer::from(key.as_ref()),
            signature,
            &ring_provider().signature_verification_algorithms,
        )
    }

    fn schemes() -> Vec<SignatureScheme> {
        ring_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

impl ServerCertVerifier for PinnedKey {
    fn verify_server_cert(
        &self,
        key: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        self.verify(key, chain)?;
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(Error::General("Drop Portal requires TLS 1.3".into()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        key: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Self::verify_signature(message, key, signature)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        Self::schemes()
    }

    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

impl ClientCertVerifier for PinnedKey {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        key: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        self.verify(key, chain)?;
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(Error::General("Drop Portal requires TLS 1.3".into()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        key: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Self::verify_signature(message, key, signature)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        Self::schemes()
    }

    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Read, net::TcpListener, thread};

    #[test]
    fn reopens_identity_and_keeps_a_corrupt_key_for_recovery() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let first = Identity::open_or_create(directory.path())?;
        let second = Identity::open_or_create(directory.path())?;
        assert_eq!(first.pairing_code(), second.pairing_code());

        let key_file = directory.path().join("drop-portal-identity.pkcs8");
        std::fs::write(&key_file, b"corrupt")?;
        assert!(Identity::open_or_create(directory.path()).is_err());
        assert_eq!(std::fs::read(key_file)?, b"corrupt");
        Ok(())
    }

    #[test]
    fn only_accepts_a_full_versioned_pairing_code() -> io::Result<()> {
        let identity = Identity::from_key(Identity::generate_key()?)?;
        let code = identity.pairing_code();
        let text = code.to_string();
        assert_eq!(format!(" {text}\n").parse::<PairingCode>()?, code);
        assert!(text[..text.len() - 1].parse::<PairingCode>().is_err());
        assert!(format!("{text}=").parse::<PairingCode>().is_err());
        assert!(text
            .replacen("gall1-", "gall2-", 1)
            .parse::<PairingCode>()
            .is_err());
        Ok(())
    }

    #[test]
    fn rejects_wrong_pins_on_either_side() -> io::Result<()> {
        for wrong_server_key in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0")?;
            let client_socket = TcpStream::connect(listener.local_addr()?)?;
            let (server_socket, _) = listener.accept()?;
            let client = Identity::from_key(Identity::generate_key()?)?;
            let server = Identity::from_key(Identity::generate_key()?)?;
            let wrong = Identity::from_key(Identity::generate_key()?)?;
            let client_pin = if wrong_server_key {
                client.pairing_code()
            } else {
                wrong.pairing_code()
            };
            let server_pin = if wrong_server_key {
                wrong.pairing_code()
            } else {
                server.pairing_code()
            };

            let timeout = Duration::from_secs(5);
            thread::scope(|scope| {
                let accepting = scope.spawn(|| server.accept(server_socket, client_pin, timeout));
                let connected = client.connect(client_socket, server_pin, timeout);
                if wrong_server_key {
                    assert!(connected.is_err());
                } else if let Ok(mut stream) = connected {
                    // The client may finish sending its handshake before the server
                    // has verified the client and returned its rejection alert.
                    assert!(stream.read_exact(&mut [0]).is_err());
                }
                assert!(accepting.join().expect("server panicked").is_err());
            });
        }
        Ok(())
    }
}
