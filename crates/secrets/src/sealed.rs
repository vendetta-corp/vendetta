//! Credentials synced through a coordinator, sealed end to end
//! (docs/dev/coordinator-credentials.md, "Sealed credentials"). The coordinator stores
//! only [`Sealed`] records: the value under a random data key `K`
//! (ChaCha20-Poly1305), and `K` sealed to each holding worker's X25519 key
//! (`seal.key`, made at enrollment) as a sealed box: a fresh ephemeral
//! X25519 key, HKDF-SHA256 over the shared secret, and ChaCha20-Poly1305
//! under the key it derives. Nothing here is a construction of its own.

use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use curve25519_dalek::montgomery::MontgomeryPoint;
use ring::{
    aead::{Aad, CHACHA20_POLY1305, LessSafeKey, NONCE_LEN, Nonce, UnboundKey},
    hkdf::{HKDF_SHA256, Salt},
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use vendetta_protocol::secrets::{SealedAnswer, SecretValue};

/// What a sealed box's key derivation names, so its keys serve nothing else.
const BOX_INFO: &[u8] = b"vendetta sealed key v1";
/// What a value's encryption binds besides its name.
const DATA_AAD: &[u8] = b"vendetta credential v1\0";
/// The longest value synced.
pub const MAX_VALUE: usize = 64 * 1024;

/// One synced credential as the coordinator keeps it, at `credentials/NAME.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sealed {
    pub name: String,
    /// Rises with every change: a new value, or a worker given its key.
    pub version: u64,
    /// base64(nonce ‖ ChaCha20-Poly1305(K, value)), bound to `name`.
    pub data: String,
    /// Each holding worker's id, and `K` sealed to its `seal_pub`.
    pub keys: BTreeMap<String, String>,
}

/// The most bytes of one sealed record.
pub const MAX_RECORD: u64 = 256 * 1024;

/// Sealed records kept one file each, `NAME.json`, private, in a folder:
/// the coordinator's copy of every synced credential, and each worker's of
/// those sealed to it.
pub struct Kept {
    dir: std::path::PathBuf,
}

impl Kept {
    pub fn new(dir: std::path::PathBuf) -> Self {
        Self { dir }
    }

    fn file(&self, name: &str) -> std::path::PathBuf {
        self.dir.join(format!("{name}.json"))
    }

    /// The record of `name`, if one is kept.
    pub fn get(&self, name: &str) -> Result<Option<Sealed>> {
        ensure!(valid_name(name), "Not a credential name: {name:?}");
        let Some(bytes) = vendetta_protocol_rt::read_state(
            &self.dir,
            &format!("{name}.json"),
            MAX_RECORD,
            "A credential is too large",
        )?
        else {
            return Ok(None);
        };
        Ok(Some(serde_json::from_slice(&bytes).with_context(|| {
            format!("Read {}", self.file(name).display())
        })?))
    }

    /// Every record kept, by name; one that cannot be read is left out.
    pub fn all(&self) -> Vec<Sealed> {
        let mut all: Vec<Sealed> = std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let name = entry
                    .file_name()
                    .to_str()?
                    .strip_suffix(".json")?
                    .to_owned();
                self.get(&name).ok().flatten()
            })
            .collect();
        all.sort_by(|a, b| a.name.cmp(&b.name));
        all
    }

    /// Keeps `sealed`, replacing the record of its name.
    pub fn put(&self, sealed: &Sealed) -> Result<()> {
        ensure!(
            valid_name(&sealed.name),
            "Not a credential name: {:?}",
            sealed.name
        );
        vendetta_protocol_rt::write_private(
            &self.file(&sealed.name),
            &serde_json::to_vec_pretty(sealed)?,
        )
    }

    /// Removes the record of `name`; whether there was one.
    pub fn remove(&self, name: &str) -> Result<bool> {
        ensure!(valid_name(name), "Not a credential name: {name:?}");
        match std::fs::remove_file(self.file(name)) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    }
}

/// A credential name: lowercase letters, digits, `.`, `_`, `-`, 1 to 64.
pub fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
}

/// `N` bytes from the system's secure random source.
pub fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow!("No random bytes"))?;
    Ok(bytes)
}

/// A fresh data key.
pub fn new_key() -> Result<[u8; 32]> {
    random()
}

/// The X25519 public key of `secret`.
pub fn public_of(secret: &[u8; 32]) -> [u8; 32] {
    MontgomeryPoint::mul_base_clamped(*secret).to_bytes()
}

fn aead(key: &[u8; 32]) -> Result<LessSafeKey> {
    Ok(LessSafeKey::new(
        UnboundKey::new(&CHACHA20_POLY1305, key).map_err(|_| anyhow!("Bad key"))?,
    ))
}

/// The box key for `shared`, between `ephemeral` and `recipient`.
fn box_key(shared: &[u8; 32], ephemeral: &[u8; 32], recipient: &[u8; 32]) -> Result<[u8; 32]> {
    ensure!(shared.iter().any(|b| *b != 0), "A sealing key of low order");
    let mut salt = [0u8; 64];
    salt[..32].copy_from_slice(ephemeral);
    salt[32..].copy_from_slice(recipient);
    let prk = Salt::new(HKDF_SHA256, &salt).extract(shared);
    let okm = prk
        .expand(&[BOX_INFO], &CHACHA20_POLY1305)
        .map_err(|_| anyhow!("Key derivation failed"))?;
    let mut key = [0u8; 32];
    okm.fill(&mut key)
        .map_err(|_| anyhow!("Key derivation failed"))?;
    Ok(key)
}

/// `key` sealed to `recipient`, an X25519 public key: base64(ephemeral ‖ ciphertext ‖ tag).
pub fn seal_key(recipient: &[u8; 32], key: &[u8; 32]) -> Result<String> {
    let ephemeral_secret: [u8; 32] = random()?;
    let ephemeral = public_of(&ephemeral_secret);
    let shared = MontgomeryPoint(*recipient)
        .mul_clamped(ephemeral_secret)
        .to_bytes();
    let boxed = box_key(&shared, &ephemeral, recipient)?;
    let mut sealed = key.to_vec();
    // A fresh key per box: one message under it, so a fixed nonce is safe.
    aead(&boxed)?
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key([0; NONCE_LEN]),
            Aad::from(BOX_INFO),
            &mut sealed,
        )
        .map_err(|_| anyhow!("Sealing failed"))?;
    let mut out = ephemeral.to_vec();
    out.extend_from_slice(&sealed);
    Ok(STANDARD.encode(out))
}

/// The data key a [`seal_key`] box holds, opened with the recipient's secret.
pub fn open_key(secret: &[u8; 32], sealed: &str) -> Result<[u8; 32]> {
    let bytes = STANDARD.decode(sealed).context("Not a sealed key")?;
    ensure!(bytes.len() == 32 + 32 + 16, "Not a sealed key");
    let ephemeral: [u8; 32] = bytes[..32].try_into()?;
    let shared = MontgomeryPoint(ephemeral).mul_clamped(*secret).to_bytes();
    let boxed = box_key(&shared, &ephemeral, &public_of(secret))?;
    let mut sealed = bytes[32..].to_vec();
    let opened = aead(&boxed)?
        .open_in_place(
            Nonce::assume_unique_for_key([0; NONCE_LEN]),
            Aad::from(BOX_INFO),
            &mut sealed,
        )
        .map_err(|_| anyhow!("This key was not sealed to this worker"))?;
    Ok(opened.try_into()?)
}

fn data_aad(name: &str) -> Vec<u8> {
    let mut aad = DATA_AAD.to_vec();
    aad.extend_from_slice(name.as_bytes());
    aad
}

/// `value` under data key `key`, bound to credential `name`.
pub fn encrypt(key: &[u8; 32], name: &str, value: &[u8]) -> Result<String> {
    ensure!(
        value.len() <= MAX_VALUE,
        "A synced credential holds at most 64 KiB"
    );
    let nonce: [u8; NONCE_LEN] = random()?;
    let mut sealed = value.to_vec();
    aead(key)?
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(data_aad(name)),
            &mut sealed,
        )
        .map_err(|_| anyhow!("Encryption failed"))?;
    let mut out = nonce.to_vec();
    out.extend_from_slice(&sealed);
    Ok(STANDARD.encode(out))
}

/// The value [`encrypt`] sealed for `name`.
pub fn decrypt(key: &[u8; 32], name: &str, data: &str) -> Result<Vec<u8>> {
    let bytes = STANDARD.decode(data).context("Not sealed data")?;
    ensure!(bytes.len() >= NONCE_LEN + 16, "Not sealed data");
    let nonce: [u8; NONCE_LEN] = bytes[..NONCE_LEN].try_into()?;
    let mut sealed = bytes[NONCE_LEN..].to_vec();
    let opened = aead(key)?
        .open_in_place(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(data_aad(name)),
            &mut sealed,
        )
        .map_err(|_| anyhow!("The credential's data does not open with its key"))?;
    Ok(opened.to_vec())
}

/// What an answer's encryption is bound to: the request it answers, which is
/// no credential's name.
fn answers(request: &str) -> String {
    format!("answer:{request}")
}

/// The owner's typed `value` for `request`, which the worker whose sealing key
/// is `public` asks: it alone can [`open_answer`].
pub fn seal_answer(public: &[u8; 32], request: &str, value: &SecretValue) -> Result<SealedAnswer> {
    let key = random()?;
    Ok(SealedAnswer {
        data: encrypt(&key, &answers(request), value.expose().as_bytes())?,
        key: seal_key(public, &key)?,
    })
}

/// The value [`seal_answer`] sealed for `request`, opened with this worker's
/// sealing key.
pub fn open_answer(secret: &[u8; 32], request: &str, sealed: &SealedAnswer) -> Result<SecretValue> {
    let key = open_key(secret, &sealed.key)?;
    let value = decrypt(&key, &answers(request), &sealed.data)?;
    Ok(SecretValue::new(
        String::from_utf8(value).map_err(|_| anyhow!("The answer is not text"))?,
    ))
}

/// A public sealing key from base64, as the registry keeps it.
pub fn public_key(base64: &str) -> Result<[u8; 32]> {
    STANDARD
        .decode(base64)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .context("Not an X25519 public key")
}

impl Sealed {
    /// A new value for `name` at `version`, under a fresh key sealed to each
    /// of `recipients` (worker id, public sealing key).
    pub fn new(
        name: &str,
        version: u64,
        value: &[u8],
        recipients: &[(String, [u8; 32])],
    ) -> Result<Self> {
        ensure!(valid_name(name), "Not a credential name: {name:?}");
        ensure!(
            !recipients.is_empty(),
            "A credential is sealed to at least one worker"
        );
        let key = new_key()?;
        let mut keys = BTreeMap::new();
        for (id, public) in recipients {
            keys.insert(id.clone(), seal_key(public, &key)?);
        }
        Ok(Self {
            name: name.to_owned(),
            version,
            data: encrypt(&key, name, value)?,
            keys,
        })
    }

    /// The data key, opened by worker `id` with its secret.
    pub fn key_for(&self, id: &str, secret: &[u8; 32]) -> Result<[u8; 32]> {
        let Some(sealed) = self.keys.get(id) else {
            bail!("{} is not sealed to this worker", self.name);
        };
        open_key(secret, sealed)
    }

    /// The value, opened by worker `id`.
    pub fn open(&self, id: &str, secret: &[u8; 32]) -> Result<Vec<u8>> {
        decrypt(&self.key_for(id, secret)?, &self.name, &self.data)
    }

    /// The next version: the same value and key, sealed also to `recipient`,
    /// by worker `id`, which holds it.
    pub fn rewrapped(
        &self,
        id: &str,
        secret: &[u8; 32],
        recipient: (&str, &[u8; 32]),
    ) -> Result<Self> {
        let key = self.key_for(id, secret)?;
        let mut next = self.clone();
        next.version += 1;
        next.keys
            .insert(recipient.0.to_owned(), seal_key(recipient.1, &key)?);
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worker() -> ([u8; 32], [u8; 32]) {
        let secret: [u8; 32] = random().unwrap();
        (secret, public_of(&secret))
    }

    #[test]
    fn a_typed_answer_opens_on_its_worker_for_its_request_alone() {
        let (mine, theirs) = (random::<32>().unwrap(), random::<32>().unwrap());
        let value = SecretValue::new("fixture-code".into());
        let sealed = seal_answer(&public_of(&mine), "9c", &value).unwrap();
        assert_eq!(open_answer(&mine, "9c", &sealed).unwrap(), value);
        assert!(open_answer(&theirs, "9c", &sealed).is_err());
        assert!(open_answer(&mine, "8c", &sealed).is_err());
        assert!(!serde_json::to_string(&sealed).unwrap().contains("fixture"));
    }

    #[test]
    fn a_value_opens_for_each_worker_it_was_sealed_to_and_no_other() {
        let (a, a_pub) = worker();
        let (b, b_pub) = worker();
        let (c, c_pub) = worker();
        let value = b"fixture-token-not-real";
        let sealed = Sealed::new(
            "claude",
            1,
            value,
            &[("a".into(), a_pub), ("b".into(), b_pub)],
        )
        .unwrap();
        assert_eq!(sealed.open("a", &a).unwrap(), value);
        assert_eq!(sealed.open("b", &b).unwrap(), value);
        assert!(sealed.open("c", &c).is_err(), "not sealed to c");
        assert!(
            sealed.open("a", &b).is_err(),
            "b's secret opens no key of a's"
        );
        // Nothing of the value is in what the coordinator keeps.
        let stored = serde_json::to_string(&sealed).unwrap();
        assert!(!stored.contains("fixture-token"));
        // Given to c by a, it opens for c at the next version, the same value.
        let given = sealed.rewrapped("a", &a, ("c", &c_pub)).unwrap();
        assert_eq!(given.version, 2);
        assert_eq!(given.data, sealed.data);
        assert_eq!(given.open("c", &c).unwrap(), value);
        let _ = c_pub;
    }

    #[test]
    fn tampering_or_another_name_fails_to_open() {
        let (a, a_pub) = worker();
        let sealed = Sealed::new("git", 1, b"value", &[("a".into(), a_pub)]).unwrap();
        let mut renamed = sealed.clone();
        renamed.name = "other".into();
        assert!(
            renamed.open("a", &a).is_err(),
            "the data is bound to its name"
        );
        let mut bytes = STANDARD.decode(&sealed.data).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
        let mut changed = sealed.clone();
        changed.data = STANDARD.encode(bytes);
        assert!(changed.open("a", &a).is_err());
        let mut key = STANDARD.decode(&sealed.keys["a"]).unwrap();
        key[40] ^= 1;
        let mut swapped = sealed.clone();
        swapped.keys.insert("a".into(), STANDARD.encode(key));
        assert!(swapped.open("a", &a).is_err());
        // A low-order point is no recipient.
        assert!(seal_key(&[0; 32], &[1; 32]).is_err());
        // Each seal is fresh: the same key sealed twice differs.
        assert_ne!(
            seal_key(&a_pub, &[7; 32]).unwrap(),
            seal_key(&a_pub, &[7; 32]).unwrap()
        );
    }

    #[test]
    fn names_are_plain() {
        for good in ["claude", "git.github", "a_b-c"] {
            assert!(valid_name(good), "{good}");
        }
        for bad in ["", "Claude", "a/b", "../x", &"a".repeat(65)] {
            assert!(!valid_name(bad), "{bad}");
        }
    }
}
