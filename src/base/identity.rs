//! This worker's keys (docs/protocol.md, "Enrollment and the link"), made on
//! first use and kept in `coordinator/` in its state, 0600: an Ed25519
//! identity (`identity.pk8`, PKCS#8), which joining a coordinator registers
//! and which signs the releases this worker publishes, and an X25519 sealing
//! key (`seal.key`), which synced credentials are sealed to. The one place
//! either is made or read.

use anyhow::{Context, Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use std::path::{Path, PathBuf};

const FOLDER: &str = "coordinator";
const IDENTITY: &str = "identity.pk8";
const SEAL: &str = "seal.key";
const MAX_BYTES: u64 = 4096;

fn folder() -> PathBuf {
    vendetta_protocol::state_directory().join(FOLDER)
}

/// The identity key, made now when there is none yet.
pub(crate) fn key() -> Result<Ed25519KeyPair> {
    key_in(&folder())
}

/// The sealing key itself, which opens the credentials synced to this worker.
pub(crate) fn seal_secret() -> Result<[u8; 32]> {
    keep(&folder(), SEAL, || {
        Ok(vendetta_secrets::sealed::random::<32>()?.to_vec())
    })?
    .try_into()
    .map_err(|_| anyhow!("{} is no X25519 key", folder().join(SEAL).display()))
}

/// The sealing key's public half, base64; the key is made now when there is none.
pub(crate) fn seal_public() -> Result<String> {
    let secret: [u8; 32] = keep(&folder(), SEAL, || {
        Ok(vendetta_secrets::sealed::random::<32>()?.to_vec())
    })?
    .try_into()
    .map_err(|_| anyhow!("{} is no X25519 key", folder().join(SEAL).display()))?;
    let public = curve25519_dalek::montgomery::MontgomeryPoint::mul_base_clamped(secret);
    Ok(STANDARD.encode(public.to_bytes()))
}

fn key_in(folder: &Path) -> Result<Ed25519KeyPair> {
    let raw = keep(folder, IDENTITY, || {
        Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new())
            .map(|document| document.as_ref().to_vec())
            .map_err(|_| anyhow!("Could not make an identity key"))
    })?;
    Ed25519KeyPair::from_pkcs8(&raw)
        .map_err(|_| anyhow!("{} is no Ed25519 key", folder.join(IDENTITY).display()))
}

/// `folder/name`'s bytes, made by `make` when it is missing: written whole
/// beside it, then linked in, so a key another process made meanwhile wins
/// and both read that one.
fn keep(folder: &Path, name: &str, make: impl FnOnce() -> Result<Vec<u8>>) -> Result<Vec<u8>> {
    vendetta_protocol::private_state_directory(folder)?;
    let path = folder.join(name);
    if !path.exists() {
        let bytes = make()?;
        let made = folder.join(format!(".{name}.{}", std::process::id()));
        let temporary = folder.join(format!(".{name}.{}.tmp", std::process::id()));
        let _ = std::fs::remove_file(&made);
        vendetta_protocol::write_atomic(
            &temporary,
            &made,
            &bytes,
            vendetta_protocol::Atomic::PRIVATE,
        )?;
        let linked = std::fs::hard_link(&made, &path);
        let _ = std::fs::remove_file(&made);
        if let Err(error) = linked
            && error.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(error).with_context(|| format!("Keep {}", path.display()));
        }
    }
    let raw = vendetta_protocol::read_state(folder, name, MAX_BYTES, "A key file is too large")?
        .with_context(|| format!("{} is gone", path.display()))?;
    ensure!(!raw.is_empty(), "{} is empty", path.display());
    Ok(raw)
}

/// The identity's public half, base64: what joining registers and what
/// another worker trusts its releases by.
pub(crate) fn public(key: &Ed25519KeyPair) -> String {
    STANDARD.encode(key.public_key().as_ref())
}

pub(crate) fn sign(key: &Ed25519KeyPair, message: &[u8]) -> String {
    STANDARD.encode(key.sign(message).as_ref())
}

/// Whether `signature` (base64) is `public`'s (base64) over `message`.
pub(crate) fn verify(public: &str, message: &[u8], signature: &str) -> bool {
    let (Ok(public), Ok(signature)) = (STANDARD.decode(public), STANDARD.decode(signature)) else {
        return false;
    };
    UnparsedPublicKey::new(&ED25519, public)
        .verify(message, &signature)
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_is_made_once_private_and_signs_what_its_public_half_verifies() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("coordinator");
        let key = key_in(&folder).unwrap();
        let again = key_in(&folder).unwrap();
        assert_eq!(public(&key), public(&again));
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(folder.join(IDENTITY))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
        let signature = sign(&key, b"release");
        assert!(verify(&public(&key), b"release", &signature));
        assert!(!verify(&public(&key), b"released", &signature));
        let other = key_in(&dir.path().join("other")).unwrap();
        assert!(!verify(&public(&other), b"release", &signature));
        assert!(!verify("not base64!", b"release", &signature));
    }
}
