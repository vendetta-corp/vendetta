//! `vendetta secret exec --github-app`: a GitHub App's private key, from the password
//! manager, signs a ten-minute JWT that buys an installation token for one repository,
//! valid an hour. Only the token reaches the command; the key and the JWT stay here, in
//! buffers zeroed when dropped, and no error holds either.

use anyhow::{Context, Result, bail, ensure};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ring::{rand::SystemRandom, signature};
use serde_json::{Value, json};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use vendetta_secret_exec::Secret;
use zeroize::Zeroizing;

/// GitHub's REST API.
pub const API: &str = "https://api.github.com";

/// How long each of the two calls may take.
const TIMEOUT: Duration = Duration::from_secs(20);

/// An App ID: digits.
pub fn valid_app_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit())
}

/// `OWNER/REPO`, each part GitHub's characters.
pub fn valid_repo(repo: &str) -> bool {
    let part = |part: &str| {
        !part.is_empty()
            && part.len() <= 100
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            && part != "."
            && part != ".."
    };
    matches!(repo.split_once('/'), Some((owner, name)) if part(owner) && part(name))
}

/// The key pair in a PEM: PKCS#1 (`RSA PRIVATE KEY`, as GitHub gives it) or PKCS#8.
fn key_pair(pem: &[u8]) -> Result<signature::RsaKeyPair> {
    let text = std::str::from_utf8(pem).context("The App's key is not a PEM file")?;
    let pkcs1 = text.contains("BEGIN RSA PRIVATE KEY");
    ensure!(
        pkcs1 || text.contains("BEGIN PRIVATE KEY"),
        "The App's key is not an RSA private key in PEM form"
    );
    let body = Zeroizing::new(
        text.lines()
            .filter(|line| !line.starts_with("-----"))
            .map(str::trim)
            .collect::<String>(),
    );
    let der = Zeroizing::new(
        STANDARD
            .decode(body.as_bytes())
            .ok()
            .context("The App's key is not valid base64")?,
    );
    let pair = if pkcs1 {
        signature::RsaKeyPair::from_der(&der)
    } else {
        signature::RsaKeyPair::from_pkcs8(&der)
    };
    pair.ok().context("The App's key is not a usable RSA key")
}

/// The JWT that authenticates as the App, from `now` (seconds) for nine minutes, back-dated
/// a minute for clock drift, as GitHub advises.
pub fn jwt(pem: &[u8], app_id: &str, now: u64) -> Result<Zeroizing<String>> {
    let pair = key_pair(pem)?;
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"RS256","typ":"JWT"}"#);
    let claims = URL_SAFE_NO_PAD.encode(
        json!({"iat": now.saturating_sub(60), "exp": now + 540, "iss": app_id}).to_string(),
    );
    let signed = format!("{header}.{claims}");
    let mut signature_bytes = vec![0; pair.public().modulus_len()];
    pair.sign(
        &signature::RSA_PKCS1_SHA256,
        &SystemRandom::new(),
        signed.as_bytes(),
        &mut signature_bytes,
    )
    .ok()
    .context("Signing with the App's key failed")?;
    Ok(Zeroizing::new(format!(
        "{signed}.{}",
        URL_SAFE_NO_PAD.encode(&signature_bytes)
    )))
}

/// GitHub's answer: its JSON, or an error naming the status and GitHub's message.
fn answer(what: &str, response: ureq::http::Response<ureq::Body>, ok: u16) -> Result<Value> {
    let status = response.status().as_u16();
    let body: Value = response
        .into_body()
        .with_config()
        .limit(64 * 1024)
        .read_json()
        .unwrap_or(Value::Null);
    if status != ok {
        let message = body["message"].as_str().unwrap_or("no message");
        let hint = match status {
            401 => ": check the App ID and that the key is the App's current one",
            404 => ": is the App installed on the repository?",
            _ => "",
        };
        bail!("GitHub refused {what} ({status}: {message}){hint}");
    }
    Ok(body)
}

/// GitHub's headers, the App's JWT among them.
fn headers<B>(request: ureq::RequestBuilder<B>, bearer: &str) -> ureq::RequestBuilder<B> {
    request
        .header("Authorization", bearer)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header("User-Agent", "vendetta")
}

/// An installation token for `repo`, minted with the App `app_id`'s key `pem`, through
/// the API at `api`.
pub fn installation_token(pem: &[u8], app_id: &str, repo: &str, api: &str) -> Result<Secret> {
    ensure!(valid_app_id(app_id), "--app-id takes the App's numeric ID");
    ensure!(valid_repo(repo), "--repo takes OWNER/REPO");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("The clock is before 1970")?
        .as_secs();
    let jwt = jwt(pem, app_id, now)?;
    let bearer = Zeroizing::new(format!("Bearer {}", jwt.as_str()));
    let agent: ureq::Agent = vendetta_http::strict(TIMEOUT).build().into();
    let api = api.trim_end_matches('/');
    let found = headers(
        agent.get(format!("{api}/repos/{repo}/installation")),
        &bearer,
    )
    .call()
    .context("Asking GitHub for the App's installation failed")?;
    let installation = answer("the App's installation", found, 200)?;
    let id = installation["id"]
        .as_u64()
        .context("GitHub's installation has no id")?;
    let name = repo.split_once('/').map(|(_, name)| name).unwrap_or(repo);
    let minted = headers(
        agent.post(format!("{api}/app/installations/{id}/access_tokens")),
        &bearer,
    )
    .send_json(json!({"repositories": [name]}))
    .context("Asking GitHub for an installation token failed")?;
    let mut token = answer("an installation token", minted, 201)?;
    match token["token"].take() {
        Value::String(token) if !token.is_empty() => Ok(Secret::from(token)),
        _ => bail!("GitHub's answer has no token"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A DER TLV's header length and content length at `der[at..]`.
    fn tlv(der: &[u8], at: usize) -> (usize, usize) {
        let first = der[at + 1] as usize;
        if first < 0x80 {
            return (2, first);
        }
        let count = first & 0x7f;
        let length = der[at + 2..at + 2 + count]
            .iter()
            .fold(0, |sum, byte| sum << 8 | *byte as usize);
        (2 + count, length)
    }

    fn pem(label: &str, der: &[u8]) -> String {
        format!(
            "-----BEGIN {label}-----\n{}\n-----END {label}-----\n",
            STANDARD.encode(der)
        )
    }

    /// A throwaway key, as PKCS#8 and as the PKCS#1 GitHub hands out: ring makes no RSA
    /// keys, and one written into the repository would read as a leaked secret.
    fn keys() -> (String, String) {
        let made = vendetta_instance::command("openssl")
            .args([
                "genpkey",
                "-algorithm",
                "RSA",
                "-pkeyopt",
                "rsa_keygen_bits:2048",
            ])
            .output()
            .expect("openssl makes the test's key");
        assert!(made.status.success());
        let text = String::from_utf8(made.stdout).unwrap();
        assert!(
            text.contains("BEGIN PRIVATE KEY"),
            "openssl wrote no PKCS#8 key"
        );
        let body: String = text
            .lines()
            .filter(|line| !line.starts_with("-----"))
            .collect();
        let der = STANDARD.decode(body).unwrap();
        // PrivateKeyInfo: SEQUENCE { INTEGER, SEQUENCE, OCTET STRING { RSAPrivateKey } }.
        let (head, _) = tlv(&der, 0);
        let mut at = head;
        for _ in 0..2 {
            let (head, length) = tlv(&der, at);
            at += head + length;
        }
        let (head, length) = tlv(&der, at);
        let pkcs1 = &der[at + head..at + head + length];
        (pem("PRIVATE KEY", &der), pem("RSA PRIVATE KEY", pkcs1))
    }

    #[test]
    fn the_jwt_is_signed_by_the_key_and_names_the_app_for_nine_minutes() {
        let (pkcs8, pkcs1) = keys();
        assert!(jwt(pkcs8.as_bytes(), "12345", 1_000_000).is_ok());
        let token = jwt(pkcs1.as_bytes(), "12345", 1_000_000).unwrap();
        let parts: Vec<&str> = token.split('.').collect();
        assert_eq!(parts.len(), 3);
        let header: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
        assert_eq!(header, json!({"alg": "RS256", "typ": "JWT"}));
        let claims: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
        assert_eq!(
            claims,
            json!({"iat": 999_940, "exp": 1_000_540, "iss": "12345"})
        );
        let pair = key_pair(pkcs1.as_bytes()).unwrap();
        let public = signature::UnparsedPublicKey::new(
            &signature::RSA_PKCS1_2048_8192_SHA256,
            pair.public().as_ref(),
        );
        public
            .verify(
                format!("{}.{}", parts[0], parts[1]).as_bytes(),
                &URL_SAFE_NO_PAD.decode(parts[2]).unwrap(),
            )
            .unwrap();
    }

    #[test]
    fn a_key_that_is_not_an_rsa_pem_is_refused_without_its_text() {
        let error = jwt(b"not a key", "1", 0).unwrap_err().to_string();
        assert!(error.contains("not an RSA private key"), "{error}");
        let broken = "-----BEGIN RSA PRIVATE KEY-----\nAAAA\n-----END RSA PRIVATE KEY-----\n";
        let error = jwt(broken.as_bytes(), "1", 0).unwrap_err().to_string();
        assert!(!error.contains("AAAA"), "{error}");
    }

    #[test]
    fn app_ids_and_repositories_are_checked() {
        assert!(valid_app_id("123456") && !valid_app_id("12a") && !valid_app_id(""));
        assert!(valid_repo("vendetta-corp/vendetta") && valid_repo("a/b.c"));
        assert!(
            !valid_repo("a") && !valid_repo("a/..") && !valid_repo("a/b/c") && !valid_repo("a/b c")
        );
    }
}
