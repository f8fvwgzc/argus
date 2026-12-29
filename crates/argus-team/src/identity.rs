//! This computer's identity on the team link.
//!
//! One Ed25519 key and one certificate that the computer signs itself. No authority stands
//! behind the certificate: another computer trusts it only because its fingerprint (the
//! SHA-256 of the certificate) was pinned at pairing. The key never leaves this computer.

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::{
    fmt, fs,
    io::Write as _,
    path::{Path, PathBuf},
    str::FromStr,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
};

use anyhow::{anyhow, bail, Context as _, Result};
use rustls::{
    crypto::CryptoProvider,
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The folder under the data folder that holds the identity files.
pub const FOLDER: &str = "team";
/// The private key (PKCS#8, DER), mode 0600. Never sent.
pub const KEY_FILE: &str = "device.key";
/// The certificate (DER), mode 0600.
pub const CERT_FILE: &str = "device.crt";

/// The name inside every device certificate. It says nothing about the computer or its user.
pub(crate) const CERT_NAME: &str = "argus-team";

/// The one crypto provider this crate uses. It is always named, because other crates of the
/// workspace compile a second provider into the same build.
pub(crate) fn provider() -> Arc<CryptoProvider> {
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    Arc::new(provider)
}

/// The SHA-256 of a device certificate: who a member is.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Fingerprint([u8; 32]);

impl Fingerprint {
    /// The fingerprint of a certificate in DER form.
    pub fn of(certificate_der: &[u8]) -> Fingerprint {
        let digest = ring::digest::digest(&ring::digest::SHA256, certificate_der);
        let mut bytes = [0u8; 32];
        bytes.copy_from_slice(digest.as_ref());
        Fingerprint(bytes)
    }

    pub fn from_bytes(bytes: [u8; 32]) -> Fingerprint {
        Fingerprint(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// 64 lowercase hex characters.
    pub fn hex(&self) -> String {
        hex(&self.0)
    }

    /// Reads 64 hex characters (either case).
    pub fn parse(text: &str) -> Option<Fingerprint> {
        let mut bytes = [0u8; 32];
        unhex(text, &mut bytes).then_some(Fingerprint(bytes))
    }
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.hex())
    }
}

impl fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Fingerprint({})", self.hex())
    }
}

impl FromStr for Fingerprint {
    type Err = anyhow::Error;
    fn from_str(text: &str) -> Result<Fingerprint> {
        Fingerprint::parse(text).ok_or_else(|| anyhow!("a fingerprint is 64 hex characters"))
    }
}

impl Serialize for Fingerprint {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.hex())
    }
}

impl<'de> Deserialize<'de> for Fingerprint {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Fingerprint, D::Error> {
        let text = String::deserialize(deserializer)?;
        Fingerprint::parse(&text).ok_or_else(|| serde::de::Error::custom("a fingerprint is 64 hex characters"))
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[usize::from(byte >> 4)] as char);
        out.push(DIGITS[usize::from(byte & 15)] as char);
    }
    out
}

/// Fills `out` from hex text of exactly twice its length. False when the text is not that.
pub(crate) fn unhex(text: &str, out: &mut [u8]) -> bool {
    let text = text.as_bytes();
    if text.len() != out.len() * 2 {
        return false;
    }
    let (pairs, _) = text.as_chunks::<2>();
    for (slot, pair) in out.iter_mut().zip(pairs) {
        let (Some(high), Some(low)) = ((pair[0] as char).to_digit(16), (pair[1] as char).to_digit(16)) else {
            return false;
        };
        *slot = (high * 16 + low) as u8;
    }
    true
}

/// Random bytes from the system.
pub(crate) fn random<const N: usize>() -> [u8; N] {
    use ring::rand::SecureRandom as _;
    let mut bytes = [0u8; N];
    ring::rand::SystemRandom::new()
        .fill(&mut bytes)
        .expect("the system gives random bytes");
    bytes
}

/// The device key and certificate.
#[derive(Clone)]
pub struct Identity {
    certificate: Vec<u8>,
    key: Vec<u8>,
    fingerprint: Fingerprint,
}

impl fmt::Debug for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The key is never printed.
        f.debug_struct("Identity")
            .field("fingerprint", &self.fingerprint)
            .finish_non_exhaustive()
    }
}

impl Identity {
    /// A fresh identity in memory. Nothing is written.
    pub fn make() -> Result<Identity> {
        let key_pair = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519).context("could not make a device key")?;
        let certificate = rcgen::CertificateParams::new(vec![CERT_NAME.to_string()])
            .context("could not describe the device certificate")?
            .self_signed(&key_pair)
            .context("could not sign the device certificate")?;
        let certificate = certificate.der().to_vec();
        Ok(Identity {
            fingerprint: Fingerprint::of(&certificate),
            certificate,
            key: key_pair.serialize_der(),
        })
    }

    /// The identity stored under `data_dir`, or `None` when none was made yet.
    ///
    /// Files that are there but do not fit each other are an error: making a fresh identity
    /// in silence would cut this computer out of every workspace.
    pub fn load(data_dir: &Path) -> Result<Option<Identity>> {
        let (key_path, cert_path) = (key_path(data_dir), cert_path(data_dir));
        let (has_key, has_cert) = (key_path.exists(), cert_path.exists());
        if !has_key && !has_cert {
            return Ok(None);
        }
        if !(has_key && has_cert) {
            bail!("one of the two device identity files is missing; reset the identity");
        }
        // A file that became readable by others is closed again before it is used.
        for path in [&key_path, &cert_path] {
            keep_private(path)?;
        }
        let key = fs::read(&key_path).context("could not read the device key")?;
        let certificate = fs::read(&cert_path).context("could not read the device certificate")?;
        let identity = Identity {
            fingerprint: Fingerprint::of(&certificate),
            certificate,
            key,
        };
        identity
            .check()
            .context("the device identity files are damaged; reset the identity")?;
        Ok(Some(identity))
    }

    /// The stored identity, made and stored now when there is none.
    pub fn load_or_make(data_dir: &Path) -> Result<Identity> {
        match Identity::load(data_dir)? {
            Some(identity) => Ok(identity),
            None => Identity::reset(data_dir),
        }
    }

    /// Makes a fresh identity and stores it over the old one. Every other computer then sees
    /// a stranger: the layer above leaves every workspace first.
    pub fn reset(data_dir: &Path) -> Result<Identity> {
        let identity = Identity::make()?;
        let folder = data_dir.join(FOLDER);
        if !folder.exists() {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            builder.mode(0o700);
            builder.create(&folder).context("could not make the team folder")?;
        }
        write_private(&key_path(data_dir), &identity.key)?;
        write_private(&cert_path(data_dir), &identity.certificate)?;
        Ok(identity)
    }

    pub fn fingerprint(&self) -> Fingerprint {
        self.fingerprint
    }

    pub(crate) fn certificate(&self) -> CertificateDer<'static> {
        CertificateDer::from(self.certificate.clone())
    }

    pub(crate) fn key(&self) -> PrivateKeyDer<'static> {
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.key.clone()))
    }

    /// The key must load and must be the certificate's key.
    fn check(&self) -> Result<()> {
        let signer = provider()
            .key_provider
            .load_private_key(self.key())
            .map_err(|_| anyhow!("the device key cannot be read"))?;
        let pair = rustls::sign::CertifiedKey::new(vec![self.certificate()], signer);
        match pair.keys_match() {
            Ok(()) | Err(rustls::Error::InconsistentKeys(rustls::InconsistentKeys::Unknown)) => Ok(()),
            Err(_) => bail!("the device key does not belong to the device certificate"),
        }
    }
}

pub fn key_path(data_dir: &Path) -> PathBuf {
    data_dir.join(FOLDER).join(KEY_FILE)
}

pub fn cert_path(data_dir: &Path) -> PathBuf {
    data_dir.join(FOLDER).join(CERT_FILE)
}

/// Writes a file that only this user can read (mode 0600), whole or not at all.
pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| anyhow!("a private file needs a name"))?;
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    let draft = path.with_file_name(format!(".{name}.{}-{count}.draft", std::process::id()));
    let _ = fs::remove_file(&draft);
    let written = (|| -> std::io::Result<()> {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        // Private from its creation on, not only after a later change of mode.
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options.open(&draft)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&draft, path)
    })();
    if let Err(error) = written {
        let _ = fs::remove_file(&draft);
        return Err(error).with_context(|| format!("could not write {name}"));
    }
    keep_private(path)
}

#[cfg(not(unix))]
fn keep_private(_path: &Path) -> Result<()> {
    Ok(())
}

#[cfg(unix)]
fn keep_private(path: &Path) -> Result<()> {
    let mode = fs::metadata(path)
        .with_context(|| format!("could not look at {}", path.display()))?
        .permissions()
        .mode();
    if mode & 0o777 != 0o600 {
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .with_context(|| format!("could not close {} to other users", path.display()))?;
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn the_identity_is_stored_private_and_stays_the_same() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Identity::load(dir.path()).unwrap().is_none());

        let made = Identity::load_or_make(dir.path()).unwrap();
        assert_eq!(mode(&key_path(dir.path())), 0o600);
        assert_eq!(mode(&cert_path(dir.path())), 0o600);
        assert_eq!(mode(&dir.path().join(FOLDER)), 0o700);
        assert_eq!(made.fingerprint().hex().len(), 64);

        let again = Identity::load_or_make(dir.path()).unwrap();
        assert_eq!(made.fingerprint(), again.fingerprint());
        let certificate = fs::read(cert_path(dir.path())).unwrap();
        assert_eq!(Fingerprint::of(&certificate), made.fingerprint());
        // No draft file stays behind.
        assert_eq!(fs::read_dir(dir.path().join(FOLDER)).unwrap().count(), 2);
    }

    #[test]
    fn a_reset_gives_another_fingerprint() {
        let dir = tempfile::tempdir().unwrap();
        let first = Identity::load_or_make(dir.path()).unwrap();
        let second = Identity::reset(dir.path()).unwrap();
        assert_ne!(first.fingerprint(), second.fingerprint());
        let loaded = Identity::load(dir.path()).unwrap().unwrap();
        assert_eq!(loaded.fingerprint(), second.fingerprint());
        assert_eq!(mode(&key_path(dir.path())), 0o600);
    }

    #[test]
    fn a_key_file_open_to_others_is_closed_on_load() {
        let dir = tempfile::tempdir().unwrap();
        Identity::load_or_make(dir.path()).unwrap();
        fs::set_permissions(key_path(dir.path()), fs::Permissions::from_mode(0o644)).unwrap();
        Identity::load(dir.path()).unwrap().unwrap();
        assert_eq!(mode(&key_path(dir.path())), 0o600);
    }

    #[test]
    fn files_that_do_not_fit_are_an_error_not_a_new_identity() {
        let dir = tempfile::tempdir().unwrap();
        let first = Identity::load_or_make(dir.path()).unwrap();

        // The key of another identity under this certificate.
        let other = Identity::make().unwrap();
        fs::write(key_path(dir.path()), &other.key).unwrap();
        assert!(Identity::load(dir.path()).is_err());
        assert!(Identity::load_or_make(dir.path()).is_err());

        // One file gone.
        fs::remove_file(key_path(dir.path())).unwrap();
        assert!(Identity::load(dir.path()).is_err());

        // Only a reset, which the user asks for, makes a new one.
        let fresh = Identity::reset(dir.path()).unwrap();
        assert_ne!(fresh.fingerprint(), first.fingerprint());
    }

    #[test]
    fn a_fingerprint_reads_back_from_its_text() {
        let fingerprint = Identity::make().unwrap().fingerprint();
        assert_eq!(Fingerprint::parse(&fingerprint.hex()), Some(fingerprint));
        assert_eq!(Fingerprint::parse(&fingerprint.hex().to_uppercase()), Some(fingerprint));
        assert_eq!(Fingerprint::parse("abc"), None);
        assert_eq!(Fingerprint::parse(&"g".repeat(64)), None);
        let json = serde_json::to_string(&fingerprint).unwrap();
        assert_eq!(json, format!("\"{}\"", fingerprint.hex()));
        assert_eq!(serde_json::from_str::<Fingerprint>(&json).unwrap(), fingerprint);
        // The key is not in the debug text.
        let identity = Identity::make().unwrap();
        assert!(!format!("{identity:?}").contains("key"));
    }
}
