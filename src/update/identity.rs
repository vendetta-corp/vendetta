//! This worker's Ed25519 identity key (docs/protocol.md, "Enrollment and the
//! link"): made once, kept in `coordinator/identity.key` (0600) in its state.
//! It signs the releases this worker publishes; joining a coordinator sends its
//! public half.

use anyhow::{Context, Result, anyhow};
use base64::Engine;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use std::path::{Path, PathBuf};

const FOLDER: &str = "coordinator";
const FILE: &str = "identity.key";
const MAX_BYTES: u64 = 4096;

fn folder() -> PathBuf {
    vendetta_protocol::state_directory().join(FOLDER)
}

/// The key, made now when there is none yet.
pub(crate) fn key() -> Result<Ed25519KeyPair> {
    key_in(&folder())
}

fn key_in(folder: &Path) -> Result<Ed25519KeyPair> {
    vendetta_protocol::private_state_directory(folder)?;
    let path = folder.join(FILE);
    if !path.exists() {
        let document = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new())
            .map_err(|_| anyhow!("Could not make an identity key"))?;
        // Written whole beside it, then linked in: a key another process made
        // meanwhile wins, and both read that one.
        let made = folder.join(format!(".{FILE}.{}", std::process::id()));
        let temporary = made.with_extension(format!("{}.tmp", std::process::id()));
        let _ = std::fs::remove_file(&made);
        vendetta_protocol::write_atomic(
            &temporary,
            &made,
            document.as_ref(),
            vendetta_protocol::Atomic::PRIVATE,
        )?;
        let linked = std::fs::hard_link(&made, &path);
        let _ = std::fs::remove_file(&made);
        if let Err(error) = linked
            && error.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(error).context("Keep the identity key");
        }
    }
    let raw =
        vendetta_protocol::read_state(folder, FILE, MAX_BYTES, "The identity key is too large")?
            .with_context(|| format!("{} is gone", path.display()))?;
    Ed25519KeyPair::from_pkcs8(&raw)
        .map_err(|_| anyhow!("{} is not an Ed25519 key", path.display()))
}

/// The key's public half, base64: what another worker trusts its releases by.
pub(crate) fn public(key: &Ed25519KeyPair) -> String {
    base64::engine::general_purpose::STANDARD.encode(key.public_key().as_ref())
}

pub(crate) fn sign(key: &Ed25519KeyPair, message: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(key.sign(message).as_ref())
}

/// Whether `signature` (base64) is `public`'s (base64) over `message`.
pub(crate) fn verify(public: &str, message: &[u8], signature: &str) -> bool {
    let engine = base64::engine::general_purpose::STANDARD;
    let (Ok(public), Ok(signature)) = (engine.decode(public), engine.decode(signature)) else {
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
        let mode = std::fs::metadata(folder.join(FILE))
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
