//! Caller tokens (docs/protocol.md, "Secrets"): `secret_caller` signs the
//! calling agent's process key so a filler that is no agent's child, such as
//! brave-mcp, can name that agent in `secret_fill`. A token holds no value;
//! it names a process, so it ends when that process does.

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::{hmac, rand::SecureRandom};
use std::{
    fs::{self, OpenOptions},
    io::{ErrorKind, Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::Path,
};

/// The signing key's file in the secrets folder (0600).
const KEY: &str = "caller.key";
const PREFIX: &str = "vc1";

fn key(dir: &Path) -> Result<hmac::Key> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .with_context(|| format!("Create {}", dir.display()))?;
    let path = dir.join(KEY);
    let mut bytes = [0u8; 32];
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
    {
        Ok(mut file) => {
            ring::rand::SystemRandom::new()
                .fill(&mut bytes)
                .map_err(|_| anyhow::anyhow!("No randomness for the caller key"))?;
            file.write_all(&bytes)?;
            file.sync_all()?;
        }
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {
            let mut file = fs::File::open(&path)?;
            file.read_exact(&mut bytes)
                .context("The caller key is unreadable")?;
        }
        Err(error) => return Err(error).context("Create the caller key"),
    }
    Ok(hmac::Key::new(hmac::HMAC_SHA256, &bytes))
}

/// A token naming `process_key`.
pub(crate) fn token(dir: &Path, process_key: &str) -> Result<String> {
    ensure!(!process_key.is_empty(), "The caller has no process key");
    let key = key(dir)?;
    let named = URL_SAFE_NO_PAD.encode(process_key);
    let tag = hmac::sign(&key, named.as_bytes());
    Ok(format!(
        "{PREFIX}.{named}.{}",
        URL_SAFE_NO_PAD.encode(tag.as_ref())
    ))
}

/// The process key `token` names, if this worker's key signed it.
pub(crate) fn process_key(dir: &Path, token: &str) -> Option<String> {
    let mut parts = token.trim().split('.');
    let (Some(PREFIX), Some(named), Some(tag), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    let tag = URL_SAFE_NO_PAD.decode(tag).ok()?;
    hmac::verify(&key(dir).ok()?, named.as_bytes(), &tag).ok()?;
    String::from_utf8(URL_SAFE_NO_PAD.decode(named).ok()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_names_its_process_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let token = token(dir.path(), "boot:42:1000").unwrap();
        assert_eq!(
            process_key(dir.path(), &token).as_deref(),
            Some("boot:42:1000")
        );
        // Another process key under the same tag, a cut token, or another
        // worker's key name nobody.
        let mut parts: Vec<&str> = token.split('.').collect();
        let other = URL_SAFE_NO_PAD.encode("boot:43:1000");
        parts[1] = &other;
        assert_eq!(process_key(dir.path(), &parts.join(".")), None);
        assert_eq!(process_key(dir.path(), &token[..token.len() - 2]), None);
        let elsewhere = tempfile::tempdir().unwrap();
        assert_eq!(process_key(elsewhere.path(), &token), None);
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(dir.path().join(KEY))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
