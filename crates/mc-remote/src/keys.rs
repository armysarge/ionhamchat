//! Who is who: each side has an Ed25519 key of its own, and TLS 1.3 shows the
//! other side that public key and nothing else (raw public keys, RFC 7250).
//! There are no certificates and nobody outside to trust. This key is not the
//! station key that encrypts and signs on the air, and never replaces it.

use mc_core::app::encryption::{read_private_key_file, write_private_key};
use mc_core::crypto::keys::PrivateKey;
use rand::TryRngCore;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::AlwaysResolvesClientRawPublicKeys;
use rustls::crypto::{verify_tls13_signature_with_raw_key, CryptoProvider};
use rustls::pki_types::{
    CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, SubjectPublicKeyInfoDer, UnixTime,
};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::server::AlwaysResolvesServerRawPublicKeys;
use rustls::sign::CertifiedKey;
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, DistinguishedName, Error, ServerConfig, SignatureScheme,
};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::Arc;

/// An Ed25519 private key in PKCS#8 (RFC 8410): this, then the 32 bytes.
const PKCS8: [u8; 16] =
    [0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20];

/// SHA-256 of a public key as TLS shows it: names a station or a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Fingerprint(pub [u8; 32]);

impl Fingerprint {
    fn of(public: &[u8]) -> Self {
        Fingerprint(Sha256::digest(public).into())
    }

    pub fn hex(&self) -> String {
        hex::encode(self.0)
    }

    pub fn from_hex(s: &str) -> Option<Self> {
        Some(Fingerprint(hex::decode(s).ok()?.try_into().ok()?))
    }
}

/// This side's key.
#[derive(Clone)]
pub struct Identity {
    key: Arc<CertifiedKey>,
    fingerprint: Fingerprint,
}

// The ring provider is deprecated for having no post-quantum key exchange; the
// alternative adds a C and cmake build to every platform (as mc-core's
// psk_lookup says).
#[allow(deprecated)]
fn provider() -> CryptoProvider {
    rustls::crypto::ring::default_provider()
}

impl Identity {
    fn from_private(private: &PrivateKey) -> Result<Self, Error> {
        let mut der = PKCS8.to_vec();
        der.extend_from_slice(private.as_ref());
        let der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(der));
        let key = provider().key_provider.load_private_key(der)?;
        let public = key.public_key().ok_or(Error::General("a key without a public half".into()))?.to_vec();
        let fingerprint = Fingerprint::of(&public);
        Ok(Identity { key: Arc::new(CertifiedKey::new(vec![CertificateDer::from(public)], key)), fingerprint })
    }

    /// A key that lives only as long as the program (tests).
    pub fn generate() -> Result<Self, Error> {
        Self::from_private(&new_private())
    }

    /// The key kept in `path`, made there the first time, readable by its
    /// owner only. A damaged file is an error: a new key would lock every
    /// paired device out without a word.
    pub fn load_or_create(path: &Path) -> std::io::Result<Self> {
        if !path.exists() {
            write_private_key(path, &new_private())?;
        }
        let private = read_private_key_file(path)?
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "not a key file"))?;
        Self::from_private(&private).map_err(std::io::Error::other)
    }

    pub fn fingerprint(&self) -> Fingerprint {
        self.fingerprint
    }
}

fn new_private() -> PrivateKey {
    let mut private = PrivateKey::new([0u8; 32]);
    rand::rngs::OsRng.try_fill_bytes(private.as_mut()).expect("the operating system provides randomness");
    private
}

/// Whether the other side's key is one to talk to.
type Known = Arc<dyn Fn(&Fingerprint) -> bool + Send + Sync>;

struct Check(Known);

impl std::fmt::Debug for Check {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Check")
    }
}

fn refused() -> Error {
    Error::InvalidCertificate(CertificateError::ApplicationVerificationFailure)
}

impl Check {
    fn key(&self, key: &CertificateDer<'_>, chain: &[CertificateDer<'_>]) -> Result<(), Error> {
        let known = chain.is_empty() && (self.0)(&Fingerprint::of(key));
        known.then_some(()).ok_or_else(refused)
    }

    /// The other side holds the private half of the key it shows.
    fn signature(
        message: &[u8],
        key: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        let key = SubjectPublicKeyInfoDer::from(key.as_ref());
        verify_tls13_signature_with_raw_key(message, &key, signed, &provider().signature_verification_algorithms)
    }
}

impl ServerCertVerifier for Check {
    fn verify_server_cert(
        &self,
        key: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        self.key(key, chain).map(|()| ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(refused())
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        key: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Self::signature(message, key, signed)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }

    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

impl ClientCertVerifier for Check {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        key: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        self.key(key, chain).map(|()| ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(refused())
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        key: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Self::signature(message, key, signed)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }

    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

/// The station's side: `known` is asked for every device's key.
pub fn station_tls(me: &Identity, known: Known) -> Result<Arc<ServerConfig>, Error> {
    let mut c = ServerConfig::builder_with_provider(Arc::new(provider()))
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_client_cert_verifier(Arc::new(Check(known)))
        .with_cert_resolver(Arc::new(AlwaysResolvesServerRawPublicKeys::new(me.key.clone())));
    c.alpn_protocols = vec![crate::wire::ALPN.to_vec()];
    // Every connection shows its key again, so a removed device cannot come
    // back on an old session's ticket.
    c.send_tls13_tickets = 0;
    c.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
    Ok(Arc::new(c))
}

/// The device's side: only the station with this fingerprint will do.
pub fn device_tls(me: &Identity, station: Fingerprint) -> Result<Arc<ClientConfig>, Error> {
    let mut c = ClientConfig::builder_with_provider(Arc::new(provider()))
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Check(Arc::new(move |f| *f == station))))
        .with_client_cert_resolver(Arc::new(AlwaysResolvesClientRawPublicKeys::new(me.key.clone())));
    c.alpn_protocols = vec![crate::wire::ALPN.to_vec()];
    c.resumption = rustls::client::Resumption::disabled();
    // The key is what names the station; no name goes out in the clear.
    c.enable_sni = false;
    Ok(Arc::new(c))
}

/// The key the other side showed in a finished handshake.
pub fn shown_key(keys: Option<&[CertificateDer<'_>]>) -> Option<Fingerprint> {
    keys.and_then(|k| k.first()).map(|k| Fingerprint::of(k))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_file_is_made_once_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("remote").join("station.key");
        let first = Identity::load_or_create(&path).unwrap().fingerprint();
        assert_eq!(Identity::load_or_create(&path).unwrap().fingerprint(), first);
        assert_ne!(Identity::generate().unwrap().fingerprint(), first);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        std::fs::write(&path, b"damaged").unwrap();
        assert!(Identity::load_or_create(&path).is_err(), "never replaced without a word");
    }

    /// RFC 8410's own example key gives the public key printed there.
    #[test]
    fn the_key_is_plain_ed25519() {
        let private = hex::decode("d4ee72dbf913584ad5b6d8f1f769f8ad3afe7c28cbf1d4fbe097a88f44755842").unwrap();
        let id = Identity::from_private(&PrivateKey::new(private.try_into().unwrap())).unwrap();
        let public = "19bf44096984cdfe8541bac167dc3b96c85086aa30b6b6cb0c5c38ad703166e1";
        let spki = hex::decode(format!("302a300506032b6570032100{public}")).unwrap();
        assert_eq!(id.fingerprint(), Fingerprint::of(&spki));
        assert_eq!(Fingerprint::from_hex(&id.fingerprint().hex()), Some(id.fingerprint()));
    }
}
